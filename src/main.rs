//! 桌面宠物 — 单文件 exe + 用户自选动画目录（WebM 透明动画）。
//! 内置 1 段待机 + 1 段点击作为兜底；其余从用户配置目录运行时纯 Rust 解码。
#![windows_subsystem = "windows"]

mod assets;
mod config;
mod gfx;
mod icon;
mod render;
mod settings;
mod theme;
mod tray;
mod webm;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, KillTimer,
    LoadCursorW, PostQuitMessage, RegisterClassW, SetCursor, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, IDC_ARROW, MF_SEPARATOR, MF_STRING,
    SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOW, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP,
    WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    GWLP_USERDATA, HWND_TOPMOST, SWP_NOSIZE, SWP_NOZORDER,
};

use assets::Library;
use render::LayeredRenderer;
use webm::{DecodeHandle, DecodedClip};

const CLASS: &str = "DesktopPetWindow";
const TIMER_FRAME: usize = 1;
const TIMER_ROTATE: usize = 2;
const TIMER_DECODE: usize = 3;
const DRAG_THRESHOLD: i32 = 6;
const ROTATE_MS: u32 = 5000;
// 高频轮询但只在帧切换时重绘：外部 WebM 使用文件自带时间戳（通常 30fps），
// 内嵌动画使用打包时记录的帧间隔。
const TICK_MS: u32 = 8;
const FRAME_INTERVAL_MS: u32 = 16; // 解析时间戳失败时的兜底间隔

// 仅在内置资源元数据缺失时用作初始窗口尺寸；实际窗口始终按当前动画原始尺寸调整。
const DEFAULT_W: i32 = 282;
const DEFAULT_H: i32 = 320;

const CMD_HIDE: i32 = 1;
const CMD_SETTINGS: i32 = 2;
const CMD_QUIT: i32 = 4;
const MK_LBUTTON: WPARAM = 1;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn log(msg: &str) {
    use std::io::Write;
    let path = config::exe_dir().join("desktop_pet_rs.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}", msg);
    }
}

fn now_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
}

#[derive(Clone, Debug)]
enum Source {
    Embedded(usize),
    External(PathBuf),
}

#[derive(Clone, Debug)]
struct VideoClip {
    name: String,
    is_click: bool,
    source: Source,
}

/// 洗牌式随机：Fisher-Yates
fn shuffled(indices: &[usize], seed: u64) -> Vec<usize> {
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

struct App {
    hwnd: HWND,
    lib: Library,
    renderer: Option<LayeredRenderer>,
    clips: Vec<VideoClip>,
    idle_clips: Vec<usize>,
    click_clips: Vec<usize>,
    idle_queue: Vec<usize>,
    idle_pos: usize,
    config: config::Config,
    current: Option<Arc<DecodedClip>>,
    current_clip: Option<usize>,
    current_frame: usize,
    click_return: Option<usize>, // 点击前播放的 idle clip 索引
    playing_click: bool,
    last_tick: Instant,
    dragging: bool,
    press_global: POINT,
    window_start: POINT,
    decoder: DecodeHandle,
    pending_clip: Option<usize>, // 正在后台解码的目标 clip
    needs_draw: bool,            // 仅在帧/动画切换时重绘
    view_w: i32,                 // 当前窗口/渲染尺寸，始终等于动画原始尺寸
    view_h: i32,
}

impl App {
    fn interval(&self) -> u32 {
        self.current
            .as_ref()
            .map(|c| c.interval_ms(self.current_frame))
            .unwrap_or(FRAME_INTERVAL_MS)
    }

    /// 按动画原始帧尺寸调整窗口与 DIB，不缩放、不拉伸。窗口位置保持不变。
    fn set_view_size(&mut self, w: u32, h: u32) {
        let w = w.max(1) as i32;
        let h = h.max(1) as i32;
        if self.view_w == w && self.view_h == h && self.renderer.is_some() {
            return;
        }
        self.view_w = w;
        self.view_h = h;
        self.renderer = LayeredRenderer::new(self.hwnd, w, h);
        unsafe {
            let mut rc: RECT = std::mem::zeroed();
            GetWindowRect(self.hwnd, &mut rc);
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                rc.left,
                rc.top,
                w,
                h,
                SWP_NOZORDER,
            );
        }
    }

    /// 加载 clip 到 current（内嵌直接解压；外部请求后台解码）
    fn load_clip(&mut self, clip_idx: usize) -> bool {
        let Some(clip) = self.clips.get(clip_idx).cloned() else {
            return false;
        };
        match clip.source {
            Source::Embedded(i) => {
                if let Some(decoded) = self.lib.export_clip(i) {
                    self.set_view_size(decoded.width, decoded.height);
                    self.current = Some(Arc::new(decoded));
                    self.current_clip = Some(clip_idx);
                    self.current_frame = 0;
                    self.last_tick = Instant::now();
                    self.needs_draw = true;
                    return true;
                }
            }
            Source::External(path) => {
                // 后台线程按路径缓存最近解码结果，命中则立即就绪
                self.decoder.request(path);
                self.pending_clip = Some(clip_idx);
                return true; // 异步：解码完成前继续播当前
            }
        }
        false
    }

    /// 后台解码就绪时切换到目标 clip
    fn apply_decoded(&mut self) {
        if self.pending_clip.is_none() {
            // 也处理点击解码
        }
        if let Some(clip) = self.decoder.take() {
            if let Some(idx) = self.pending_clip.take() {
                self.set_view_size(clip.width, clip.height);
                self.current = Some(clip);
                self.current_clip = Some(idx);
                self.current_frame = 0;
                self.last_tick = Instant::now();
                self.needs_draw = true;
            }
        }
    }

    fn rotate(&mut self) {
        if self.idle_clips.is_empty() || self.playing_click {
            return;
        }
        self.idle_pos += 1;
        if self.idle_pos >= self.idle_queue.len() {
            self.idle_queue = shuffled(&self.idle_clips, now_seed());
            self.idle_pos = 0;
        }
        let idx = self.idle_queue[self.idle_pos];
        self.load_clip(idx);
    }

    fn do_click(&mut self) {
        if self.click_clips.is_empty() || self.playing_click {
            return;
        }
        let idx = self.click_clips[(now_seed() as usize) % self.click_clips.len()];
        self.click_return = self.current_clip;
        self.playing_click = true;
        self.load_clip(idx);
    }

    fn tick(&mut self) {
        let count = self.current.as_ref().map(|c| c.frame_count).unwrap_or(0);
        if count == 0 {
            return;
        }
        let interval = self.interval();
        let elapsed = self.last_tick.elapsed().as_millis() as u32;
        if elapsed >= interval {
            let advance = (elapsed / interval) as usize;
            // 保留除不尽的余量，避免 30fps 动画被聚合成 25fps。
            self.last_tick = Instant::now() - Duration::from_millis((elapsed % interval) as u64);
            let wrapped = self.current_frame + advance >= count;
            self.current_frame = (self.current_frame + advance) % count;
            self.needs_draw = true;
            if self.playing_click && wrapped {
                self.playing_click = false;
                if let Some(ret) = self.click_return.take() {
                    self.load_clip(ret);
                }
            }
        }

        if !self.needs_draw {
            return;
        }
        self.needs_draw = false;
        let fi = self.current_frame;
        let dims = self.current.as_ref().map(|c| (c.width, c.height));
        let frame = self.current.as_ref().and_then(|c| c.frame(fi));
        if let (Some((w, h)), Some(frame)) = (dims, frame) {
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.draw(frame, w, h);
            }
        }
    }

    fn hide(&self) {
        unsafe { ShowWindow(self.hwnd, SW_HIDE); }
    }

    fn popup_menu(&self, x: i32, y: i32) {
        unsafe {
            let menu = CreatePopupMenu();
            AppendMenuW(menu, MF_STRING, CMD_HIDE as usize, wide("隐藏").as_ptr());
            AppendMenuW(menu, MF_STRING, CMD_SETTINGS as usize, wide("动画目录设置…").as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            AppendMenuW(menu, MF_STRING, CMD_QUIT as usize, wide("退出").as_ptr());
            TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_RIGHTBUTTON,
                x,
                y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
        }
    }

    /// 重新扫描配置目录，重建 clip 列表与队列
    fn rebuild_clips(&mut self, cfg: config::Config) {
        self.config = cfg.clone();
        let mut clips = Vec::new();
        // 内置：优先取 assets 中的第一段 idle 与第一段 click
        if !cfg.disable_builtin {
            for (idx, meta) in self.lib.metas.iter().enumerate() {
                if meta.kind == 0 && !clips.iter().any(|c: &VideoClip| !c.is_click) {
                    clips.push(VideoClip {
                        name: meta.name.clone(),
                        is_click: false,
                        source: Source::Embedded(idx),
                    });
                } else if meta.kind == 1 && !clips.iter().any(|c: &VideoClip| c.is_click) {
                    clips.push(VideoClip {
                        name: meta.name.clone(),
                        is_click: true,
                        source: Source::Embedded(idx),
                    });
                }
            }
        }
        // 外部目录
        for p in config::Config::collect_webm(&cfg.idle_dirs) {
            clips.push(VideoClip {
                name: p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                is_click: false,
                source: Source::External(p),
            });
        }
        for p in config::Config::collect_webm(&cfg.click_dirs) {
            clips.push(VideoClip {
                name: p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                is_click: true,
                source: Source::External(p),
            });
        }
        self.idle_clips = clips.iter().enumerate().filter(|(_, c)| !c.is_click).map(|(i, _)| i).collect();
        self.click_clips = clips.iter().enumerate().filter(|(_, c)| c.is_click).map(|(i, _)| i).collect();
        self.idle_queue = shuffled(&self.idle_clips, now_seed());
        self.idle_pos = 0;
        log(&format!(
            "重建动画列表: idle={}, click={}",
            self.idle_clips.len(),
            self.click_clips.len()
        ));
        self.clips = clips;
    }
}

unsafe fn app_from(hwnd: HWND) -> Option<&'static mut App> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if ptr.is_null() {
        None
    } else {
        Some(&mut *ptr)
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            match (wparam & 0xffff) as i32 {
                CMD_HIDE => {
                    if let Some(app) = app_from(hwnd) {
                        app.hide();
                    }
                }
                CMD_SETTINGS => {
                    if let Some(app) = app_from(hwnd) {
                        let cfg = app.config.clone();
                        let new_cfg = settings::open(hwnd, &cfg);
                        app.rebuild_clips(new_cfg);
                        if let Some(first) = app.idle_queue.first().copied() {
                            app.load_clip(first);
                        }
                    }
                }
                CMD_QUIT => PostQuitMessage(0),
                _ => {}
            }
            0
        }
        tray::TRAY_CALLBACK => {
            let reason = (lparam & 0xffff) as u32;
            if reason == 0x0205 {
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                if let Some(app) = app_from(hwnd) {
                    app.popup_menu(pt.x, pt.y);
                }
            }
            0
        }
        WM_TIMER => {
            if let Some(app) = app_from(hwnd) {
                match wparam as usize {
                    TIMER_FRAME => app.tick(),
                    TIMER_ROTATE => app.rotate(),
                    TIMER_DECODE => {
                        if app.decoder.is_ready() {
                            app.apply_decoded();
                        }
                    }
                    _ => {}
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            if let Some(app) = app_from(hwnd) {
                let mut pt = POINT {
                    x: (lparam & 0xffff) as i16 as i32,
                    y: ((lparam >> 16) & 0xffff) as i16 as i32,
                };
                ClientToScreen(hwnd, &mut pt);
                app.press_global = pt;
                let mut rc: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut rc);
                app.window_start = POINT { x: rc.left, y: rc.top };
                app.dragging = false;
                SetCapture(hwnd);
            }
            0
        }
        WM_MOUSEMOVE => {
            if let Some(app) = app_from(hwnd) {
                if wparam & MK_LBUTTON != 0 {
                    let mut pt = POINT {
                        x: (lparam & 0xffff) as i16 as i32,
                        y: ((lparam >> 16) & 0xffff) as i16 as i32,
                    };
                    ClientToScreen(hwnd, &mut pt);
                    let dx = pt.x - app.press_global.x;
                    let dy = pt.y - app.press_global.y;
                    if !app.dragging && dx.abs() + dy.abs() >= DRAG_THRESHOLD {
                        app.dragging = true;
                    }
                    if app.dragging {
                        SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            app.window_start.x + dx,
                            app.window_start.y + dy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER,
                        );
                    }
                }
            }
            0
        }
        WM_LBUTTONUP => {
            if let Some(app) = app_from(hwnd) {
                ReleaseCapture();
                if !app.dragging {
                    app.do_click();
                }
                app.dragging = false;
            }
            0
        }
        WM_RBUTTONUP => {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            if let Some(app) = app_from(hwnd) {
                app.popup_menu(pt.x, pt.y);
            }
            0
        }
        WM_SETCURSOR => {
            unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_ARROW)); }
            1
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_FRAME);
            KillTimer(hwnd, TIMER_ROTATE);
            KillTimer(hwnd, TIMER_DECODE);
            tray::remove(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    unsafe {
        // 声明 DPI 感知，避免高 DPI 下 GetSystemMetrics 返回缩放后尺寸导致窗口落到屏幕外
        let _ = windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );

        let Some(lib) = assets::load_embedded() else {
            log("资源加载失败");
            return;
        };
        let cfg = config::Config::load();
        log(&format!(
            "启动: 内嵌{}段, idle目录{:?}, click目录{:?}",
            lib.metas.len(),
            cfg.idle_dirs,
            cfg.click_dirs
        ));

        let (init_w, init_h) = lib
            .metas
            .first()
            .map(|m| (m.width as i32, m.height as i32))
            .unwrap_or((DEFAULT_W, DEFAULT_H));
        let hinstance = GetModuleHandleW(std::ptr::null());
        let cls = wide(CLASS);
        let app_icon = icon::create();
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinstance;
        wc.lpszClassName = cls.as_ptr();
        wc.hIcon = app_icon;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        RegisterClassW(&wc);

        let title = wide("桌面宠物");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            400,
            300,
            init_w,
            init_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }

        let renderer = LayeredRenderer::new(hwnd, init_w, init_h);
        let decoder = webm::spawn_decoder(FRAME_INTERVAL_MS);

        let mut app = Box::new(App {
            hwnd,
            lib,
            renderer,
            clips: Vec::new(),
            idle_clips: Vec::new(),
            click_clips: Vec::new(),
            idle_queue: Vec::new(),
            idle_pos: 0,
            config: cfg.clone(),
            current: None,
            current_clip: None,
            current_frame: 0,
            click_return: None,
            playing_click: false,
            last_tick: Instant::now(),
            dragging: false,
            press_global: POINT { x: 0, y: 0 },
            window_start: POINT { x: 0, y: 0 },
            decoder,
            pending_clip: None,
            needs_draw: true,
            view_w: init_w,
            view_h: init_h,
        });

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *app as *mut App) as isize);
        app.rebuild_clips(cfg);

        tray::add(hwnd, app_icon);

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            (screen_w - init_w) / 2,
            (screen_h - init_h) / 2,
            init_w,
            init_h,
            SWP_NOZORDER,
        );
        ShowWindow(hwnd, SW_SHOW);

        if let Some(first) = app.idle_queue.first().copied() {
            app.load_clip(first);
        }
        // 若首个是外部（异步），先兜底播内嵌首帧，避免空白
        if app.current.is_none() {
            if let Some(decoded) = app.lib.export_clip(0) {
                app.set_view_size(decoded.width, decoded.height);
                app.current = Some(Arc::new(decoded));
                app.current_frame = 0;
                app.last_tick = Instant::now();
                app.needs_draw = true;
            }
        }
        app.tick();

        SetTimer(hwnd, TIMER_FRAME, TICK_MS, None);
        SetTimer(hwnd, TIMER_ROTATE, ROTATE_MS, None);
        SetTimer(hwnd, TIMER_DECODE, 50, None);

        let mut msg: windows_sys::Win32::UI::WindowsAndMessaging::MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = &app;
    }
}
