//! 资源目录设置窗口（全自绘卡片风格，参考 cursor-use-stat）。
//!   - 圆角无标题栏窗口 + 渐变背景 + 自绘卡片/按钮 + hover 效果
//!   - 两个目录卡片：浏览添加（可多次）/ 逐项移除 / 清空
//!   - 保存后写入 exe 同级的 pet_config.json
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, GetStockObject, GradientFill, ScreenToClient, SelectObject,
    SetBkMode, SetTextColor, CreateRoundRectRgn, HFONT, HDC, PAINTSTRUCT, TRIVERTEX, GRADIENT_RECT,
    InvalidateRect, SetWindowRgn,
    CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, FF_SWISS,
    GRADIENT_FILL_RECT_V, HOLLOW_BRUSH, OUT_TT_PRECIS, TRANSPARENT, DT_CENTER, DT_END_ELLIPSIS,
    DT_LEFT, DT_SINGLELINE, DT_VCENTER,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, GetWindowRect, GetWindowLongPtrW, IsWindow, LoadCursorW, PostQuitMessage,
    RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_QUIT, GWLP_USERDATA, HTCAPTION, HTCLIENT, IDC_ARROW, MSG,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WNDCLASSW, WS_CLIPCHILDREN, WS_POPUP,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};

use crate::config::Config;
use crate::{gfx, theme};

const CLASS: &str = "DesktopPetSettingsCardV1";
const FONT: &str = "Microsoft YaHei UI";

const IDC_CLOSE: i32 = 1;
const IDC_IDLE_ADD: i32 = 2;
const IDC_IDLE_CLEAR: i32 = 3;
const IDC_CLICK_ADD: i32 = 4;
const IDC_CLICK_CLEAR: i32 = 5;
const IDC_SAVE: i32 = 6;
const IDC_CANCEL: i32 = 7;
const IDC_IDLE_ITEM: i32 = 100;
const IDC_CLICK_ITEM: i32 = 200;
const IDC_IDLE_ITEM_END: i32 = IDC_IDLE_ITEM + MAX_ROWS as i32 - 1;
const IDC_CLICK_ITEM_END: i32 = IDC_CLICK_ITEM + MAX_ROWS as i32 - 1;

const BASE_W: i32 = 648;
// 加高窗口让常见数量（5 个）目录全部可见；更多目录用滚轮滚动。
const BASE_H: i32 = 720;
const MAX_ROWS: usize = 32;
const CS_HREDRAW: u32 = 0x0002;
const CS_VREDRAW: u32 = 0x0001;

static mut DPI: i32 = 96;

fn scale(v: i32) -> i32 {
    let d = unsafe { DPI };
    ((v as f64) * (d as f64) / 96.0).round() as i32
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
    RECT { left: l, top: t, right: r, bottom: b }
}

fn pt_in(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn colorref(rgb: (u8, u8, u8)) -> u32 {
    ((rgb.2 as u32) << 16) | ((rgb.1 as u32) << 8) | rgb.0 as u32
}

// ---------------- 文件夹选择（SHBrowseForFolder，多次添加） ----------------

static BROWSE_START: Mutex<String> = Mutex::new(String::new());

pub fn pick_folders(parent: HWND) -> Vec<PathBuf> {
    unsafe {
        let mut title = wide("选择一个动画目录（可多次浏览添加多个）");
        let start = BROWSE_START.lock().unwrap().clone();
        let start_w = if start.is_empty() { Vec::new() } else { wide(&start) };
        let mut display: Vec<u16> = vec![0u16; 260];
        let mut bi: windows_sys::Win32::UI::Shell::BROWSEINFOW = std::mem::zeroed();
        bi.hwndOwner = parent;
        bi.pszDisplayName = display.as_mut_ptr();
        bi.lpszTitle = title.as_mut_ptr();
        bi.ulFlags = 0x0001 | 0x0040 | 0x0010; // RETURNONLYFSDIRS | NEWDIALOGSTYLE | EDITBOX
        if !start_w.is_empty() {
            bi.lpfn = Some(browse_callback);
            bi.lParam = start_w.as_ptr() as isize;
        }
        let pidl = windows_sys::Win32::UI::Shell::SHBrowseForFolderW(&bi);
        if pidl.is_null() { return Vec::new(); }
        let mut path: Vec<u16> = vec![0u16; 260];
        let ok = windows_sys::Win32::UI::Shell::SHGetPathFromIDListW(pidl, path.as_mut_ptr());
        CoTaskMemFree(pidl as *const c_void);
        if ok == 0 { return Vec::new(); }
        let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
        let pb = PathBuf::from(OsString::from_wide(&path[..len]));
        if let Ok(mut g) = BROWSE_START.lock() {
            *g = pb.to_string_lossy().into_owned();
        }
        vec![pb]
    }
}

unsafe extern "system" fn browse_callback(hwnd: HWND, msg: u32, _lparam: isize, lpdata: isize) -> i32 {
    if msg == 1 {
        let path = lpdata as *const u16;
        if !path.is_null() {
            SendMessageW(hwnd, 0x0463, 1, path as isize); // BFFM_SETSELECTIONW
        }
    }
    0
}

// ---------------- 布局 ----------------

struct CardLayout {
    card: RECT,
    title: RECT,
    badge: RECT,
    list: RECT,
    rows: Vec<RECT>,
    removes: Vec<RECT>,
    add: RECT,
    clear: RECT,
}

struct Layout {
    close: RECT,
    header_title: RECT,
    header_sub: RECT,
    idle: CardLayout,
    click: CardLayout,
    footer_hint: RECT,
    save: RECT,
    cancel: RECT,
}

fn card_layout(card: RECT, rows: usize) -> CardLayout {
    let p = scale(16);
    let title = rect(card.left + p, card.top + scale(12), card.right - p - scale(64), card.top + scale(34));
    let badge = rect(card.right - p - scale(64), card.top + scale(12), card.right - p, card.top + scale(34));
    let list_top = card.top + scale(58);
    let list_bottom = card.bottom - scale(54);
    let list = rect(card.left + p, list_top, card.right - p, list_bottom);
    let row_h = scale(27);
    let mut row_rects = Vec::new();
    let mut removes = Vec::new();
    for i in 0..rows {
        let t = list_top + i as i32 * row_h;
        if t + row_h > list_bottom { break; }
        row_rects.push(rect(list.left, t, list.right, t + row_h));
        removes.push(rect(list.right - scale(25), t + (row_h - scale(20)) / 2, list.right - scale(5), t + (row_h - scale(20)) / 2 + scale(20)));
    }
    let by = card.bottom - scale(44);
    let bh = scale(32);
    let add = rect(card.left + p, by, card.left + p + scale(128), by + bh);
    let clear = rect(card.left + p + scale(138), by, card.left + p + scale(138) + scale(92), by + bh);
    CardLayout { card, title, badge, list, rows: row_rects, removes, add, clear }
}

fn layout(w: i32, h: i32, idle_rows: usize, click_rows: usize) -> Layout {
    let pad = scale(26);
    let close = rect(w - pad - scale(26), scale(16), w - pad, scale(42));
    let header_title = rect(pad, scale(20), w - pad - scale(60), scale(50));
    let header_sub = rect(pad, scale(50), w - pad - scale(60), scale(78));

    let content_top = scale(94);
    let footer_h = scale(88);
    let content_bottom = h - footer_h - scale(6);
    let gap = scale(14);
    let card_h = (content_bottom - content_top - gap) / 2;
    let idle_card = rect(pad, content_top, w - pad, content_top + card_h);
    let click_card = rect(pad, content_top + card_h + gap, w - pad, content_bottom);

    let footer_top = h - footer_h;
    let footer_hint = rect(pad, footer_top + scale(8), w - pad, footer_top + scale(26));
    let by = footer_top + scale(36);
    let bh = scale(38);
    let bw = scale(96);
    let cancel = rect(w - pad - bw, by, w - pad, by + bh);
    let save = rect(cancel.left - scale(12) - bw, by, cancel.left - scale(12), by + bh);

    Layout {
        close, header_title, header_sub,
        idle: card_layout(idle_card, idle_rows),
        click: card_layout(click_card, click_rows),
        footer_hint, save, cancel,
    }
}

struct DlgState {
    parent: HWND,
    base_cfg: Config,
    idle_dirs: Vec<PathBuf>,
    click_dirs: Vec<PathBuf>,
    idle_scroll: usize,
    click_scroll: usize,
    hover_id: i32,
    result: Option<Config>,
}

unsafe fn state_from(hwnd: HWND) -> Option<&'static mut DlgState> {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DlgState;
    if p.is_null() { None } else { Some(&mut *p) }
}

fn hit_test(s: &DlgState, x: i32, y: i32, w: i32, h: i32) -> i32 {
    let l = layout(w, h, s.idle_dirs.len().min(MAX_ROWS), s.click_dirs.len().min(MAX_ROWS));
    for (i, r) in l.idle.removes.iter().enumerate() {
        if pt_in(r, x, y) { return IDC_IDLE_ITEM + i as i32; }
    }
    for (i, r) in l.click.removes.iter().enumerate() {
        if pt_in(r, x, y) { return IDC_CLICK_ITEM + i as i32; }
    }
    for (id, r) in [
        (IDC_CLOSE, l.close),
        (IDC_SAVE, l.save),
        (IDC_CANCEL, l.cancel),
        (IDC_IDLE_ADD, l.idle.add),
        (IDC_IDLE_CLEAR, l.idle.clear),
        (IDC_CLICK_ADD, l.click.add),
        (IDC_CLICK_CLEAR, l.click.clear),
    ] {
        if pt_in(&r, x, y) { return id; }
    }
    0
}

unsafe fn invalidate(hwnd: HWND) {
    InvalidateRect(hwnd, std::ptr::null(), 0);
}

unsafe fn close_dialog(hwnd: HWND) {
    if let Some(s) = state_from(hwnd) {
        EnableWindow(s.parent, 1);
        SetForegroundWindow(s.parent);
    }
    DestroyWindow(hwnd);
}

unsafe fn save_and_close(hwnd: HWND) {
    if let Some(s) = state_from(hwnd) {
        let mut cfg = s.base_cfg.clone();
        cfg.idle_dirs = s.idle_dirs.clone();
        cfg.click_dirs = s.click_dirs.clone();
        let _ = cfg.save();
        s.result = Some(cfg);
        EnableWindow(s.parent, 1);
        SetForegroundWindow(s.parent);
    }
    DestroyWindow(hwnd);
}

// ---------------- 消息处理 ----------------

unsafe extern "system" fn dlg_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                if let Some(s) = state_from(hwnd) { paint(hdc, hwnd, s); }
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
        WM_NCHITTEST => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x, y };
            ScreenToClient(hwnd, &mut pt);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let l = layout(rc.right, rc.bottom, 0, 0);
            if pt.y >= 0 && pt.y < scale(80) && !pt_in(&l.close, pt.x, pt.y) {
                return HTCAPTION as LRESULT;
            }
            return HTCLIENT as LRESULT;
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let id = state_from(hwnd).map(|s| hit_test(s, x, y, rc.right, rc.bottom)).unwrap_or(0);
            let changed = state_from(hwnd).map(|s| s.hover_id != id).unwrap_or(false);
            if changed {
                if let Some(s) = state_from(hwnd) { s.hover_id = id; }
                invalidate(hwnd);
            }
            return 0;
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16;
            let mut pt = POINT {
                x: (lparam & 0xFFFF) as i16 as i32,
                y: ((lparam >> 16) & 0xFFFF) as i16 as i32,
            };
            ScreenToClient(hwnd, &mut pt);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            if let Some(s) = state_from(hwnd) {
                let l = layout(rc.right, rc.bottom, s.idle_dirs.len().min(MAX_ROWS), s.click_dirs.len().min(MAX_ROWS));
                let target = if pt_in(&l.idle.card, pt.x, pt.y) {
                    Some((&mut s.idle_scroll, s.idle_dirs.len(), l.idle.rows.len()))
                } else if pt_in(&l.click.card, pt.x, pt.y) {
                    Some((&mut s.click_scroll, s.click_dirs.len(), l.click.rows.len()))
                } else {
                    None
                };
                if let Some((scroll, total, rows)) = target {
                    if rows > 0 {
                        let max_scroll = total.saturating_sub(rows);
                        let next = if delta > 0 {
                            (*scroll).saturating_sub(1)
                        } else if delta < 0 {
                            (*scroll).saturating_add(1).min(max_scroll)
                        } else {
                            *scroll
                        };
                        if next != *scroll {
                            *scroll = next;
                            invalidate(hwnd);
                        }
                    }
                }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let id = state_from(hwnd).map(|s| hit_test(s, x, y, rc.right, rc.bottom)).unwrap_or(0);
            handle_click(hwnd, id);
            return 0;
        }
        WM_KEYDOWN => {
            match wparam as u32 {
                k if k == VK_ESCAPE as u32 => close_dialog(hwnd),
                k if k == VK_RETURN as u32 => save_and_close(hwnd),
                _ => {}
            }
            return 0;
        }
        WM_CLOSE => { close_dialog(hwnd); return 0; }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn handle_click(hwnd: HWND, id: i32) {
    match id {
        0 => {}
        IDC_CLOSE | IDC_CANCEL => close_dialog(hwnd),
        IDC_SAVE => save_and_close(hwnd),
        IDC_IDLE_ADD | IDC_CLICK_ADD => {
            let picked = pick_folders(hwnd);
            if picked.is_empty() { return; }
            if let Some(s) = state_from(hwnd) {
                let target = if id == IDC_IDLE_ADD { &mut s.idle_dirs } else { &mut s.click_dirs };
                for p in picked { if !target.contains(&p) { target.push(p); } }
            }
            invalidate(hwnd);
        }
        IDC_IDLE_CLEAR => {
            if let Some(s) = state_from(hwnd) {
                s.idle_dirs.clear();
                s.idle_scroll = 0;
            }
            invalidate(hwnd);
        }
        IDC_CLICK_CLEAR => {
            if let Some(s) = state_from(hwnd) {
                s.click_dirs.clear();
                s.click_scroll = 0;
            }
            invalidate(hwnd);
        }
        IDC_IDLE_ITEM..=IDC_IDLE_ITEM_END => {
            let visible = (id - IDC_IDLE_ITEM) as usize;
            if let Some(s) = state_from(hwnd) {
                let idx = s.idle_scroll + visible;
                if idx < s.idle_dirs.len() {
                    s.idle_dirs.remove(idx);
                }
                if s.idle_scroll >= s.idle_dirs.len() {
                    s.idle_scroll = s.idle_dirs.len().saturating_sub(1);
                }
            }
            invalidate(hwnd);
        }
        IDC_CLICK_ITEM..=IDC_CLICK_ITEM_END => {
            let visible = (id - IDC_CLICK_ITEM) as usize;
            if let Some(s) = state_from(hwnd) {
                let idx = s.click_scroll + visible;
                if idx < s.click_dirs.len() {
                    s.click_dirs.remove(idx);
                }
                if s.click_scroll >= s.click_dirs.len() {
                    s.click_scroll = s.click_dirs.len().saturating_sub(1);
                }
            }
            invalidate(hwnd);
        }
        _ => {}
    }
}

// ---------------- 绘制 ----------------

unsafe fn paint(hdc: HDC, hwnd: HWND, s: &DlgState) {
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let (w, h) = (rc.right, rc.bottom);
    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old = SelectObject(mem, bmp);
    draw_all(mem, w, h, s);
    BitBlt(hdc, 0, 0, w, h, mem, 0, 0, 0x00CC0020);
    SelectObject(mem, old);
    DeleteObject(bmp);
    DeleteDC(mem);
}

unsafe fn draw_all(hdc: HDC, w: i32, h: i32, s: &DlgState) {
    grad_v(hdc, &rect(0, 0, w, h), theme::BG_TOP, theme::BG_BOTTOM);
    let l = layout(w, h, s.idle_dirs.len().min(MAX_ROWS), s.click_dirs.len().min(MAX_ROWS));

    text(hdc, &l.header_title, "动画目录设置", scale(21), theme::BRAND, 700, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    text(hdc, &l.header_sub, "选择宠物播放 WebM 动画的文件夹 · 可添加多个目录，随机轮播", scale(11), theme::BRAND_SUB, 400, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    draw_close_btn(hdc, &l.close, s.hover_id == IDC_CLOSE);

    draw_card(hdc, &l.idle, "轮播动画目录", "待机时随机播放这些目录里的 WebM", &s.idle_dirs, s.idle_scroll, s.hover_id, IDC_IDLE_ADD, IDC_IDLE_CLEAR, IDC_IDLE_ITEM);
    draw_card(hdc, &l.click, "点击动画目录", "点击宠物时播放这些目录里的 WebM", &s.click_dirs, s.click_scroll, s.hover_id, IDC_CLICK_ADD, IDC_CLICK_CLEAR, IDC_CLICK_ITEM);

    text(hdc, &l.footer_hint, "设置保存在 exe 同级的 pet_config.json · 重启宠物后生效", scale(10), theme::MUTED, 400, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    draw_btn(hdc, &l.cancel, "取消", false, s.hover_id == IDC_CANCEL);
    draw_btn(hdc, &l.save, "保存设置", true, s.hover_id == IDC_SAVE);
}

unsafe fn draw_card(
    hdc: HDC,
    l: &CardLayout,
    title: &str,
    subtitle: &str,
    dirs: &[PathBuf],
    scroll: usize,
    hover: i32,
    add_id: i32,
    clear_id: i32,
    item_base: i32,
) {
    gfx::round_rect_fill(hdc, &l.card, scale(theme::R_CARD), theme::CARD_BG);
    gfx::round_rect_stroke(hdc, &l.card, scale(theme::R_CARD), theme::CARD_BORDER, 1);

    text(hdc, &l.title, title, scale(14), theme::BRAND, 700, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let sub_r = rect(l.title.left, l.title.bottom + scale(2), l.card.right - scale(16), l.title.bottom + scale(18));
    let visible = dirs.len().saturating_sub(scroll).min(l.rows.len());
    let sub_text = if dirs.len() > l.rows.len() {
        format!("{} · 滚轮查看 {}-{}/{}", subtitle, scroll + 1, scroll + visible, dirs.len())
    } else {
        subtitle.to_string()
    };
    text(hdc, &sub_r, &sub_text, scale(9), theme::MUTED, 400, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

    gfx::round_rect_fill(hdc, &l.badge, scale(10), theme::CARD_DROP_BG);
    text(hdc, &l.badge, &format!("{} 个", dirs.len()), scale(10), theme::DROP_BORDER, 600, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    gfx::round_rect_fill(hdc, &l.list, scale(10), theme::CARD_DROP_BG);

    if dirs.is_empty() {
        text(hdc, &l.list, "还没有目录，点下方「浏览添加…」选择文件夹", scale(11), theme::MUTED, 400, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    } else {
        for i in 0..visible {
            let r = &l.rows[i];
            let row_hover = hover == item_base + i as i32;
            if row_hover { gfx::round_rect_fill(hdc, r, scale(8), (235, 242, 252)); }
            let d = scale(8);
            let cy = (r.top + r.bottom) / 2;
            gfx::ellipse_fill(hdc, &rect(r.left + scale(10), cy - d / 2, r.left + scale(10) + d, cy + d / 2),
                if (scroll + i) % 2 == 0 { theme::BTN_PRIMARY } else { theme::ACCENT });
            let label = rect(r.left + scale(26), r.top, r.right - scale(34), r.bottom);
            let shown = dirs[scroll + i].to_string_lossy().into_owned();
            text(hdc, &label, &shown, scale(11), theme::TEXT, 500, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let rm = l.removes[i];
            let rm_hover = hover == item_base + i as i32;
            if rm_hover { gfx::ellipse_fill(hdc, &rm, theme::ERROR); }
            text(hdc, &rm, "×", scale(13), if rm_hover { theme::BTN_PRIMARY_TEXT } else { theme::BRAND_SUB }, 600, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    }

    draw_btn(hdc, &l.add, "+ 浏览添加…", true, hover == add_id);
    draw_btn(hdc, &l.clear, "清空", false, hover == clear_id);
}

unsafe fn draw_btn(hdc: HDC, r: &RECT, label: &str, primary: bool, hover: bool) {
    let rad = scale(theme::R_BTN);
    if primary {
        let bg = if hover { theme::BTN_PRIMARY_HOVER } else { theme::BTN_PRIMARY };
        gfx::round_rect_fill(hdc, r, rad, bg);
        text(hdc, r, label, scale(12), theme::BTN_PRIMARY_TEXT, 600, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    } else {
        let border = if hover { theme::DROP_BORDER_HOVER } else { theme::BTN_GHOST_BORDER };
        gfx::round_rect_fill(hdc, r, rad, theme::BTN_GHOST);
        gfx::round_rect_stroke(hdc, r, rad, border, 1);
        text(hdc, r, label, scale(12), theme::TEXT, 500, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

unsafe fn draw_close_btn(hdc: HDC, r: &RECT, hover: bool) {
    if hover { gfx::round_rect_fill(hdc, r, scale(8), (235, 242, 252)); }
    text(hdc, r, "×", scale(16), theme::BRAND_SUB, 400, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

unsafe fn grad_v(hdc: HDC, r: &RECT, top: (u8, u8, u8), bottom: (u8, u8, u8)) {
    let mut v = [
        TRIVERTEX { x: r.left, y: r.top, Red: (top.0 as u16) << 8, Green: (top.1 as u16) << 8, Blue: (top.2 as u16) << 8, Alpha: 0xFF00 },
        TRIVERTEX { x: r.right, y: r.bottom, Red: (bottom.0 as u16) << 8, Green: (bottom.1 as u16) << 8, Blue: (bottom.2 as u16) << 8, Alpha: 0xFF00 },
    ];
    let mut mesh = [GRADIENT_RECT { UpperLeft: 0, LowerRight: 1 }];
    GradientFill(hdc, v.as_mut_ptr(), 2, mesh.as_mut_ptr() as *const _, 1, GRADIENT_FILL_RECT_V);
}

unsafe fn text(hdc: HDC, r: &RECT, s: &str, size: i32, rgb: (u8, u8, u8), weight: i32, flags: u32) {
    let hfont = make_font(size, weight);
    let old = SelectObject(hdc, hfont);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, colorref(rgb));
    let w: Vec<u16> = OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect();
    let mut rr = *r;
    DrawTextW(hdc, w.as_ptr(), -1, &mut rr, flags);
    SelectObject(hdc, old);
    DeleteObject(hfont);
}

unsafe fn make_font(size: i32, weight: i32) -> HFONT {
    let f = wide(FONT);
    CreateFontW(
        -size, 0, 0, 0, weight, 0, 0, 0,
        DEFAULT_CHARSET as u32,
        OUT_TT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        (DEFAULT_PITCH | FF_SWISS) as u32,
        f.as_ptr(),
    )
}

// ---------------- 入口 ----------------

pub fn open(parent: HWND, cfg: &Config) -> Config {
    unsafe {
        let dpi = GetDpiForWindow(parent);
        if dpi > 0 { DPI = dpi as i32; }

        let instance = GetModuleHandleW(std::ptr::null());
        let cls = wide(CLASS);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(dlg_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: GetStockObject(HOLLOW_BRUSH) as _,
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls.as_ptr(),
        };
        RegisterClassW(&wc);

        let mut state = Box::new(DlgState {
            parent,
            base_cfg: cfg.clone(),
            idle_dirs: cfg.idle_dirs.clone(),
            click_dirs: cfg.click_dirs.clone(),
            idle_scroll: 0,
            click_scroll: 0,
            hover_id: 0,
            result: None,
        });

        let cw = scale(BASE_W);
        let ch = scale(BASE_H);
        let mut pr: RECT = std::mem::zeroed();
        GetWindowRect(parent, &mut pr);
        let mut x = pr.left + ((pr.right - pr.left) - cw) / 2;
        let mut y = pr.top + ((pr.bottom - pr.top) - ch) / 2 - scale(20);
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        if x < scale(8) { x = scale(8); }
        if y < scale(8) { y = scale(8); }
        if x + cw > sw { x = sw - cw - scale(8); }
        if y + ch > sh { y = sh - ch - scale(8); }

        EnableWindow(parent, 0);
        let hwnd = CreateWindowExW(
            0, cls.as_ptr(), std::ptr::null(),
            WS_POPUP | WS_CLIPCHILDREN,
            x, y, cw, ch,
            parent, std::ptr::null_mut(), instance, std::ptr::null(),
        );
        if hwnd.is_null() {
            EnableWindow(parent, 1);
            return cfg.clone();
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state.as_mut() as *mut DlgState as isize);

        let r = scale(18) * 2;
        let hrgn = CreateRoundRectRgn(0, 0, cw + 1, ch + 1, r, r);
        if !hrgn.is_null() { SetWindowRgn(hwnd, hrgn, 1); }

        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while IsWindow(hwnd) != 0 {
            if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) <= 0 { break; }
            if msg.message == WM_QUIT { PostQuitMessage(0); break; }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let result = state.result.clone().unwrap_or_else(|| cfg.clone());
        EnableWindow(parent, 1);
        SetForegroundWindow(parent);
        result
    }
}
