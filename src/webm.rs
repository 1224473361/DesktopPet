//! WebM 透明动画运行时解码（纯 Rust，零外部依赖）。
//!
//! VP9 透明动画的 alpha 通道存放在 WebM 的 BlockAdditions 里，是独立的第二路 VP9 帧。
//! 本模块：
//!   1. 用自写 EBML 解析器把每个 BlockGroup 拆成「主色帧」+「alpha 帧」；
//!   2. 用 rusty_vp9 分别解码为 YUV420 和灰度；
//!   3. YUV420 -> RGB，alpha 灰度 -> A，合成 RGBA 帧；
//!   4. 后台线程循环解码写入共享缓冲，主线程按帧间隔取帧渲染（不阻塞 UI）。
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use rusty_vp9::{Error as Vp9Error, Vp9Decoder};

// ---------------- EBML 解析 ----------------

/// 读取 EBML vint（size 用）：返回 (值不含标记位, 字节数, unknown 标记值)
fn read_vint(d: &[u8], p: usize) -> Option<(u64, usize, u64)> {
    let b = *d.get(p)?;
    if b == 0 {
        return None;
    }
    let mut len = 1usize;
    let mut flag = 0x80u8;
    while len <= 8 && (b & flag) == 0 {
        flag >>= 1;
        len += 1;
    }
    if len > 8 {
        return None;
    }
    let mut value = (b & (flag - 1)) as u64;
    for i in 1..len {
        value = (value << 8) | (*d.get(p + i)? as u64);
    }
    let unknown = (1u64 << (7 * len)) - 1;
    Some((value, len, unknown))
}

/// 读取 EBML Element ID：返回 (id, 字节数)
fn read_id(d: &[u8], p: usize) -> Option<(u32, usize)> {
    let b = *d.get(p)?;
    if b == 0 {
        return None;
    }
    let mut len = 1usize;
    let mut flag = 0x80u8;
    while len <= 4 && (b & flag) == 0 {
        flag >>= 1;
        len += 1;
    }
    if len > 4 {
        return None;
    }
    let mut id = 0u32;
    for i in 0..len {
        id = (id << 8) | (*d.get(p + i)? as u32);
    }
    Some((id, len))
}

/// 解析一段 EBML 区域内的直接子元素，返回 (id, 数据起点, 数据长度)
fn parse_elems(d: &[u8], start: usize, end: usize) -> Vec<(u32, usize, usize)> {
    let mut p = start;
    let mut out = Vec::new();
    while p < end {
        let Some((eid, il)) = read_id(d, p) else {
            break;
        };
        let Some((size, sl, unknown)) = read_vint(d, p + il) else {
            break;
        };
        let ds = p + il + sl;
        let size = if size == unknown { end.saturating_sub(ds) } else { size as usize };
        if ds + size > end {
            break;
        }
        out.push((eid, ds, size));
        p = ds + size;
    }
    out
}

const ID_SEGMENT: u32 = 0x18538067;
const ID_INFO: u32 = 0x1549A966;
const ID_TIMECODE_SCALE: u32 = 0x2AD7B1;
const ID_TRACKS: u32 = 0x1654AE6B;
const ID_TRACK_ENTRY: u32 = 0xAE;
const ID_VIDEO: u32 = 0xE0;
const ID_PIXEL_WIDTH: u32 = 0xB0;
const ID_PIXEL_HEIGHT: u32 = 0xBA;
const ID_CLUSTER: u32 = 0x1F43B675;
const ID_CLUSTER_TIMECODE: u32 = 0xE7;
const ID_BLOCK_GROUP: u32 = 0xA0;
const ID_BLOCK: u32 = 0xA1;
const ID_SIMPLE_BLOCK: u32 = 0xA3;
const ID_BLOCK_ADDITIONS: u32 = 0x75A1;
const ID_BLOCK_MORE: u32 = 0xA6;
const ID_BLOCK_ADDITIONAL: u32 = 0xA5;

/// 从 WebM 中分离出主色 VP9 帧序列、alpha VP9 帧序列与每帧时间戳。
struct RawStream {
    main: Vec<Vec<u8>>,
    alpha: Vec<Vec<u8>>,
    /// 每帧绝对时间戳（毫秒），与 main 一一对应
    times_ms: Vec<i64>,
    width: u32,
    height: u32,
}

/// 读取无符号大端整数（最多 8 字节）。
fn read_uint_be(d: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in d.iter().take(8) {
        v = (v << 8) | b as u64;
    }
    v
}

fn parse_webm(data: &[u8]) -> Option<RawStream> {
    let top = parse_elems(data, 0, data.len());
    let (sp, ss) = top
        .iter()
        .find(|(id, _, _)| *id == ID_SEGMENT)
        .map(|(_, p, s)| (*p, *s))?;
    let seg = parse_elems(data, sp, sp + ss);

    // TimecodeScale 默认 1ms（1_000_000ns）；示例文件显式写成 0x0F4240。
    let mut scale_ns = 1_000_000u64;
    if let Some((ip, is)) = seg.iter().find(|(id, _, _)| *id == ID_INFO).map(|(_, p, s)| (*p, *s)) {
        for (id, p, s) in parse_elems(data, ip, ip + is) {
            if id == ID_TIMECODE_SCALE {
                scale_ns = read_uint_be(&data[p..p + s]);
            }
        }
    }

    // 视频尺寸（取 Tracks -> TrackEntry -> Video -> PixelWidth/Height）
    let mut width = 0u32;
    let mut height = 0u32;
    if let Some((tp, ts)) = seg
        .iter()
        .find(|(id, _, _)| *id == ID_TRACKS)
        .map(|(_, p, s)| (*p, *s))
    {
        for (id, p, s) in parse_elems(data, tp, tp + ts) {
            if id != ID_TRACK_ENTRY {
                continue;
            }
            for (vid, vp, vs) in parse_elems(data, p, p + s) {
                if vid != ID_VIDEO {
                    continue;
                }
                for (eid, ep, es) in parse_elems(data, vp, vp + vs) {
                    if eid == ID_PIXEL_WIDTH {
                        width = read_uint_be(&data[ep..ep + es]) as u32;
                    } else if eid == ID_PIXEL_HEIGHT {
                        height = read_uint_be(&data[ep..ep + es]) as u32;
                    }
                }
            }
        }
    }

    let mut main = Vec::new();
    let mut alpha = Vec::new();
    let mut times_ms = Vec::new();
    for (cid, cp, cs) in &seg {
        if *cid != ID_CLUSTER {
            continue;
        }
        let cluster_elems = parse_elems(data, *cp, cp + cs);
        // Cluster Timecode 是该 cluster 第一帧的绝对时间戳（按 TimecodeScale 缩放）。
        let cluster_ms = cluster_elems
            .iter()
            .find(|(id, _, _)| *id == ID_CLUSTER_TIMECODE)
            .map(|(_, p, s)| (read_uint_be(&data[*p..*p + *s]) as f64 * scale_ns as f64 / 1_000_000.0) as i64)
            .unwrap_or(0);

        for (eid, p, s) in cluster_elems {
            if eid == ID_BLOCK_GROUP {
                let mut block: Option<(Vec<u8>, i16)> = None;
                let mut alpha_frame: Option<Vec<u8>> = None;
                for (bid, bp, bs) in parse_elems(data, p, p + s) {
                    if bid == ID_BLOCK {
                        // Block payload: track number(vint) + timecode(2) + flags(1) + VP9 frame
                        if let Some((_, tvl, _)) = read_vint(data, bp) {
                            let frame_start = bp + tvl + 3;
                            if frame_start < bp + bs {
                                let rel = i16::from_be_bytes([data[bp + tvl], data[bp + tvl + 1]]);
                                block = Some((data[frame_start..bp + bs].to_vec(), rel));
                            }
                        }
                    } else if bid == ID_BLOCK_ADDITIONS {
                        'more: for (mid, mp, ms) in parse_elems(data, bp, bp + bs) {
                            if mid != ID_BLOCK_MORE {
                                continue;
                            }
                            for (aid, ap, ass) in parse_elems(data, mp, mp + ms) {
                                if aid == ID_BLOCK_ADDITIONAL {
                                    alpha_frame = Some(data[ap..ap + ass].to_vec());
                                    break 'more;
                                }
                            }
                        }
                    }
                }
                if let Some((frame, rel)) = block {
                    main.push(frame);
                    times_ms.push(cluster_ms + rel as i64);
                    if let Some(a) = alpha_frame {
                        alpha.push(a);
                    }
                }
            } else if eid == ID_SIMPLE_BLOCK {
                if let Some((_, tvl, _)) = read_vint(data, p) {
                    let frame_start = p + tvl + 3;
                    if frame_start < p + s {
                        let rel = i16::from_be_bytes([data[p + tvl], data[p + tvl + 1]]);
                        main.push(data[frame_start..p + s].to_vec());
                        times_ms.push(cluster_ms + rel as i64);
                    }
                }
            }
        }
    }

    if width == 0 || height == 0 || main.is_empty() {
        return None;
    }
    Some(RawStream { main, alpha, times_ms, width, height })
}

/// 根据 WebM 时间戳生成每帧播放间隔；时间戳与帧数不一致时用中位间隔兜底。
fn frame_intervals(times_ms: &[i64], frame_count: usize, fallback_ms: u32) -> Vec<u32> {
    if frame_count == 0 {
        return Vec::new();
    }
    let clamp = |d: i64| -> u32 {
        if d <= 0 { fallback_ms.max(1) } else { (d as u32).clamp(1, 1000) }
    };
    if times_ms.len() == frame_count && times_ms.len() >= 2 {
        let mut out = Vec::with_capacity(frame_count);
        for i in 0..frame_count {
            let d = if i + 1 < frame_count {
                times_ms[i + 1] - times_ms[i]
            } else {
                times_ms[frame_count - 1] - times_ms[frame_count - 2]
            };
            out.push(clamp(d));
        }
        return out;
    }
    let mut diffs: Vec<i64> = times_ms.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0).collect();
    if diffs.is_empty() {
        return vec![fallback_ms.max(1); frame_count];
    }
    diffs.sort_unstable();
    let median = clamp(diffs[diffs.len() / 2]);
    vec![median; frame_count]
}

// ---------------- VP9 解码 + RGBA 合成 ----------------

/// BT.601 限制范围 YUV -> RGB（整数运算，避免浮点拖慢）。
#[inline]
fn yuv_to_rgb(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
    // Y 范围 [16,235], U/V [16,240]
    let c = y - 16;
    let d = u - 128;
    let e = v - 128;
    let r = (298 * c + 409 * e + 128) >> 8;
    let g = (298 * c - 100 * d - 208 * e + 128) >> 8;
    let b = (298 * c + 516 * d + 128) >> 8;
    (
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
    )
}

/// 解码一个 WebM 文件为 RGBA 帧序列，保留 VP9 帧的原始尺寸（不缩放、不拉伸）。
fn decode_webm(path: &Path, fallback_interval_ms: u32) -> Option<DecodedClip> {
    let data = std::fs::read(path).ok()?;
    let raw = parse_webm(&data)?;

    // 主色解码
    let mut dec_main = Vp9Decoder::new();
    let mut yuv_frames: Vec<rusty_vp9::DecodedFrame> = Vec::new();
    for (i, pkt) in raw.main.iter().enumerate() {
        if dec_main.push(pkt, Some(i as i64)).is_err() {
            continue;
        }
        loop {
            match dec_main.next_frame() {
                Ok(f) => yuv_frames.push(f),
                Err(Vp9Error::Again) => break,
                Err(_) => break,
            }
        }
    }

    // alpha 解码（灰度，取 planes[0]）
    let mut dec_alpha = Vp9Decoder::new();
    let mut alpha_frames: Vec<Vec<u8>> = Vec::new();
    for (i, pkt) in raw.alpha.iter().enumerate() {
        if dec_alpha.push(pkt, Some(i as i64)).is_err() {
            continue;
        }
        loop {
            match dec_alpha.next_frame() {
                Ok(f) => {
                    let w = f.width as usize;
                    let h = f.height as usize;
                    let stride = f.strides[0];
                    let mut gray = vec![0u8; w * h];
                    for y in 0..h {
                        gray[y * w..(y + 1) * w]
                            .copy_from_slice(&f.planes[0][y * stride..y * stride + w]);
                    }
                    alpha_frames.push(gray);
                }
                Err(Vp9Error::Again) => break,
                Err(_) => break,
            }
        }
    }

    if yuv_frames.is_empty() {
        return None;
    }
    let alpha_count = alpha_frames.len();

    // 合成 RGBA 帧
    let mut native_frames: Vec<Vec<u8>> = Vec::with_capacity(yuv_frames.len());
    for (fi, f) in yuv_frames.iter().enumerate() {
        let w = f.width as usize;
        let h = f.height as usize;
        let ys = f.strides[0];
        let us = f.strides.get(1).copied().unwrap_or(0);
        let vs = f.strides.get(2).copied().unwrap_or(0);
        let has_alpha = !alpha_frames.is_empty();
        let a_gray = if has_alpha {
            Some(&alpha_frames[fi.min(alpha_count - 1)])
        } else {
            None
        };
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            let uv_y = y / 2;
            for x in 0..w {
                let yy = f.planes[0][y * ys + x] as i32;
                let (r, g, b) = if f.planes.len() >= 3 && us > 0 && vs > 0 {
                    let uv_x = x / 2;
                    let uu = f.planes[1][uv_y * us + uv_x] as i32;
                    let vv = f.planes[2][uv_y * vs + uv_x] as i32;
                    yuv_to_rgb(yy, uu, vv)
                } else {
                    let v = yy.clamp(0, 255) as u8;
                    (v, v, v)
                };
                // alpha 帧与 Y 同尺寸，直接按 (x,y) 取灰度；越界兜底 255
                let a = a_gray
                    .map(|g| g.get(y * w + x).copied().unwrap_or(255))
                    .unwrap_or(255);
                let d = (y * w + x) * 4;
                rgba[d] = r;
                rgba[d + 1] = g;
                rgba[d + 2] = b;
                rgba[d + 3] = a;
            }
        }
        native_frames.push(rgba);
    }

    let (out_w, out_h) = yuv_frames
        .first()
        .map(|f| (f.width, f.height))
        .unwrap_or((raw.width, raw.height));
    let frame_count = native_frames.len();
    let intervals_ms = frame_intervals(&raw.times_ms, frame_count, fallback_interval_ms);
    Some(DecodedClip {
        frames: native_frames,
        frame_count,
        interval_ms: fallback_interval_ms,
        intervals_ms,
        width: out_w,
        height: out_h,
        name: path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
    })
}

/// 解码后的 RGBA 动画片段
#[derive(Clone)]
pub struct DecodedClip {
    pub frames: Vec<Vec<u8>>,
    pub frame_count: usize,
    /// 兜底帧间隔（内嵌动画使用）
    pub interval_ms: u32,
    /// WebM 每帧原始间隔（外部动画使用，空则用 interval_ms）
    pub intervals_ms: Vec<u32>,
    pub width: u32,
    pub height: u32,
    pub name: String,
}

impl DecodedClip {
    pub fn frame(&self, i: usize) -> Option<&[u8]> {
        if self.frame_count == 0 {
            return None;
        }
        self.frames.get(i % self.frame_count).map(|v| v.as_slice())
    }

    /// 当前帧的播放间隔（毫秒）。
    pub fn interval_ms(&self, i: usize) -> u32 {
        if self.intervals_ms.len() == self.frame_count && i < self.frame_count {
            self.intervals_ms[i].max(1)
        } else {
            self.interval_ms.max(1)
        }
    }
}

// ---------------- 后台解码器 ----------------

/// 解码请求：把某个 webm 路径解码到共享缓冲
pub struct DecodeHandle {
    pub stop: Arc<AtomicBool>,
    pub buffer: Arc<Mutex<Option<Arc<DecodedClip>>>>,
    pub ready: Arc<AtomicBool>,
    pub path: Arc<Mutex<Option<PathBuf>>>,
    generation: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl DecodeHandle {
    /// 请求解码新文件（异步）。同一路径重复请求也会重新置为就绪。
    pub fn request(&self, path: PathBuf) {
        *self.path.lock().unwrap() = Some(path);
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.ready.store(false, Ordering::SeqCst);
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    /// 取当前解码结果（若就绪）
    pub fn take(&self) -> Option<Arc<DecodedClip>> {
        if !self.is_ready() {
            return None;
        }
        self.buffer.lock().unwrap().clone()
    }
}

impl Drop for DecodeHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

/// 启动后台解码线程。用 generation 判断新请求，避免同一路径重复请求时漏就绪；
/// 同时缓存最近 8 段解码结果，减少轮播重复解码开销。
pub fn spawn_decoder(fallback_interval_ms: u32) -> DecodeHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let buffer = Arc::new(Mutex::new(None::<Arc<DecodedClip>>));
    let ready = Arc::new(AtomicBool::new(false));
    let path = Arc::new(Mutex::new(None::<PathBuf>));
    let generation = Arc::new(AtomicU64::new(0));

    let stop2 = stop.clone();
    let buffer2 = buffer.clone();
    let ready2 = ready.clone();
    let path2 = path.clone();
    let generation2 = generation.clone();
    let worker = thread::spawn(move || {
        let mut last_gen = 0u64;
        let mut cache: HashMap<PathBuf, Arc<DecodedClip>> = HashMap::new();
        let mut order: VecDeque<PathBuf> = VecDeque::new();
        const CACHE_LIMIT: usize = 8;

        while !stop2.load(Ordering::SeqCst) {
            let gen = generation2.load(Ordering::SeqCst);
            if gen != last_gen {
                last_gen = gen;
                let req = path2.lock().unwrap().clone();
                if let Some(p) = req {
                    let clip = if let Some(cached) = cache.get(&p) {
                        cached.clone()
                    } else {
                        match decode_webm(&p, fallback_interval_ms) {
                            Some(decoded) => {
                                let arc = Arc::new(decoded);
                                cache.insert(p.clone(), arc.clone());
                                order.push_back(p.clone());
                                while order.len() > CACHE_LIMIT {
                                    if let Some(old) = order.pop_front() {
                                        cache.remove(&old);
                                    }
                                }
                                arc
                            }
                            None => {
                                ready2.store(false, Ordering::SeqCst);
                                continue;
                            }
                        }
                    };
                    *buffer2.lock().unwrap() = Some(clip);
                    ready2.store(true, Ordering::SeqCst);
                }
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
    });

    DecodeHandle {
        stop,
        buffer,
        ready,
        path,
        generation,
        worker: Some(worker),
    }
}

/// 同步解码（用于启动时首帧，避免闪烁）
pub fn decode_sync(path: &Path, fallback_interval_ms: u32) -> Option<DecodedClip> {
    decode_webm(path, fallback_interval_ms)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_native_timestamps() {
        let Ok(path) = std::env::var("DPET_TEST_WEBM") else { return };
        let data = std::fs::read(&path).expect("read webm");
        let raw = super::parse_webm(&data).expect("parse webm");
        let intervals = super::frame_intervals(&raw.times_ms, raw.main.len(), 16);
        assert!(!intervals.is_empty());
        assert_eq!(intervals[0], 30, "示例 WebM 应为 30ms/帧（约 33fps）");
        let clip = super::decode_webm(std::path::Path::new(&path), 16).expect("decode webm");
        assert_eq!((clip.width, clip.height), (raw.width, raw.height), "解码后必须保留原始尺寸");
    }
}
