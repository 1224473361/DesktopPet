//! 内嵌动画资源：解析 build_assets.py 生成的 assets.bin，按需 zlib 解压为 RGBA 帧。
//! 运行时零外部依赖：不需要 ffmpeg、不需要 WebM 文件。
use std::sync::Mutex;

const MAGIC: &[u8; 4] = b"DPET";
const KIND_IDLE: u32 = 0;

/// 只保留最近一段的解压缓存（避免每次渲染都解压，切换时解压一次）
struct Cache {
    index: usize,
    clip: DecodedClip,
}

/// 一段动画的压缩元数据（帧数据在 blob 中，按需解压）
pub struct ClipMeta {
    pub name: String,
    pub kind: u32,
    pub width: u32,
    pub height: u32,
    pub frame_interval_ms: u32,
    pub frame_count: usize,
    offsets: Vec<(usize, usize)>, // 每帧 (压缩数据起点, 长度) 相对 blob
}

/// 已解压的动画帧（当前播放的那一段）
pub struct DecodedClip {
    pub width: u32,
    pub height: u32,
    pub frame_interval_ms: u32,
    pub frame_count: usize,
    pub frames: Vec<u8>,
}

impl DecodedClip {
    pub fn frame(&self, index: usize) -> &[u8] {
        let n = (self.width as usize) * (self.height as usize) * 4;
        let i = index % self.frame_count;
        &self.frames[i * n..(i + 1) * n]
    }
}

/// 资源库：只保留压缩数据（7.5MB），按需解压到缓存
pub struct Library {
    pub metas: Vec<ClipMeta>,
    pub idle_indices: Vec<usize>,
    pub click_indices: Vec<usize>,
    blob: &'static [u8],
    cache: Mutex<Option<Cache>>,
}

fn read_u32(data: &[u8], pos: &mut usize) -> Option<u32> {
    let v = u32::from_le_bytes(data.get(*pos..*pos + 4)?.try_into().ok()?);
    *pos += 4;
    Some(v)
}

impl Library {
    pub fn load(blob: &'static [u8]) -> Option<Self> {
        if blob.len() < 12 || &blob[..4] != MAGIC {
            crate::log("资源 magic 校验失败");
            return None;
        }
        let mut pos = 4usize;
        let _version = read_u32(blob, &mut pos)?;
        let count = read_u32(blob, &mut pos)? as usize;

        let mut metas = Vec::with_capacity(count);
        let mut idle_indices = Vec::new();
        let mut click_indices = Vec::new();

        for i in 0..count {
            let kind = read_u32(blob, &mut pos)?;
            let name_len = read_u32(blob, &mut pos)? as usize;
            let name = String::from_utf8_lossy(blob.get(pos..pos + name_len)?).into_owned();
            pos += name_len;

            let width = read_u32(blob, &mut pos)?;
            let height = read_u32(blob, &mut pos)?;
            let frame_interval_ms = read_u32(blob, &mut pos)?;
            let frame_count = read_u32(blob, &mut pos)? as usize;

            let mut offsets = Vec::with_capacity(frame_count);
            for _ in 0..frame_count {
                let comp_len = read_u32(blob, &mut pos)? as usize;
                let start = pos;
                let end = start + comp_len;
                if end > blob.len() {
                    crate::log(&format!("段 {} 帧数据越界", i));
                    return None;
                }
                offsets.push((start, comp_len));
                pos = end;
            }

            if kind == KIND_IDLE {
                idle_indices.push(i);
            } else {
                click_indices.push(i);
            }
            metas.push(ClipMeta {
                name,
                kind,
                width,
                height,
                frame_interval_ms,
                frame_count,
                offsets,
            });
        }

        Some(Library {
            metas,
            idle_indices,
            click_indices,
            blob,
            cache: Mutex::new(None),
        })
    }

    /// 确保目标段已解压进缓存（切换动画时调用一次）
    pub fn ensure(&self, index: usize) -> bool {
        let mut guard = match self.cache.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        if guard.as_ref().map(|c| c.index) == Some(index) {
            return true;
        }
        let Some(meta) = self.metas.get(index) else {
            return false;
        };
        let n = (meta.width as usize) * (meta.height as usize) * 4;
        let mut frames = Vec::with_capacity(n * meta.frame_count);
        for (fi, &(start, len)) in meta.offsets.iter().enumerate() {
            let comp = &self.blob[start..start + len];
            let Ok(raw) = miniz_oxide::inflate::decompress_to_vec_zlib(comp) else {
                crate::log(&format!("段 {} 第{}帧 解压失败", index, fi));
                return false;
            };
            if raw.len() != n {
                crate::log(&format!("段 {} 第{}帧 解压长度不符: {} != {}", index, fi, raw.len(), n));
                return false;
            }
            frames.extend_from_slice(&raw);
        }
        *guard = Some(Cache {
            index,
            clip: DecodedClip {
                width: meta.width,
                height: meta.height,
                frame_interval_ms: meta.frame_interval_ms,
                frame_count: meta.frame_count,
                frames,
            },
        });
        true
    }

    /// 拷贝当前缓存段的指定帧到缓冲区（不返回 guard，避免借用冲突）
    pub fn copy_frame(&self, index: usize, frame_index: usize, out: &mut [u8]) -> bool {
        let guard = match self.cache.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        let Some(cache) = guard.as_ref() else {
            return false;
        };
        if cache.index != index {
            return false;
        }
        let frame = cache.clip.frame(frame_index);
        if frame.len() != out.len() {
            return false;
        }
        out.copy_from_slice(frame);
        true
    }

    /// 把内嵌段整体解压为 RGBA 帧序列（供统一播放器使用）。
    pub fn export_clip(&self, index: usize) -> Option<crate::webm::DecodedClip> {
        if !self.ensure(index) {
            return None;
        }
        let meta = self.metas.get(index)?;
        let n = (meta.width as usize) * (meta.height as usize) * 4;
        let guard = self.cache.lock().ok()?;
        let cache = guard.as_ref()?;
        if cache.index != index {
            return None;
        }
        let mut frames = Vec::with_capacity(meta.frame_count);
        for fi in 0..meta.frame_count {
            frames.push(cache.clip.frames[fi * n..(fi + 1) * n].to_vec());
        }
        Some(crate::webm::DecodedClip {
            frames,
            frame_count: meta.frame_count,
            interval_ms: meta.frame_interval_ms,
            intervals_ms: Vec::new(),
            width: meta.width,
            height: meta.height,
            name: meta.name.clone(),
        })
    }

    /// 洗牌式随机序列：Fisher-Yates，一轮内不重复
    pub fn shuffled_indices(indices: &[usize], seed: u64) -> Vec<usize> {
        let mut v = indices.to_vec();
        if v.is_empty() {
            return v;
        }
        let mut state = seed | 1;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for i in (1..v.len()).rev() {
            let j = (next() as usize) % (i + 1);
            v.swap(i, j);
        }
        v
    }
}

const ASSETS: &[u8] = include_bytes!("assets.bin");

pub fn load_embedded() -> Option<Library> {
    Library::load(ASSETS)
}
