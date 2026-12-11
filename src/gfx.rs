//! 抗锯齿圆角绘制（GDI+），供自绘界面共用。
//! 参考 cursor-use-stat：GDI 的 RoundRect 边缘是硬像素阶梯，用 GDI+ 画圆角更平滑。
use std::ptr;
use std::sync::Once;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::Graphics::GdiPlus::*;

static STARTUP: Once = Once::new();
static mut TOKEN: usize = 0;

fn ensure_init() {
    STARTUP.call_once(|| unsafe {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let mut token: usize = 0;
        if GdiplusStartup(&mut token, &input, ptr::null_mut()) == 0 {
            TOKEN = token;
        }
    });
}

unsafe fn argb(rgb: (u8, u8, u8)) -> u32 {
    0xFF000000 | ((rgb.0 as u32) << 16) | ((rgb.1 as u32) << 8) | rgb.2 as u32
}

unsafe fn with_graphics<F: FnOnce(*mut GpGraphics)>(hdc: HDC, f: F) {
    ensure_init();
    let mut g: *mut GpGraphics = ptr::null_mut();
    if GdipCreateFromHDC(hdc, &mut g) != 0 || g.is_null() {
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    f(g);
    GdipFlush(g, FlushIntentionFlush);
    GdipDeleteGraphics(g);
}

unsafe fn add_round_rect(path: *mut GpPath, r: &RECT, radius: i32) {
    let x = r.left as f32 + 0.5;
    let y = r.top as f32 + 0.5;
    let w = ((r.right - r.left) as f32 - 1.0).max(0.0);
    let h = ((r.bottom - r.top) as f32 - 1.0).max(0.0);
    if radius <= 0 {
        GdipAddPathRectangle(path, x, y, w, h);
        return;
    }
    let d = (radius as f32 * 2.0).min(w).min(h);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
}

unsafe fn add_ellipse(path: *mut GpPath, r: &RECT) {
    GdipAddPathEllipse(
        path,
        r.left as f32 + 0.5,
        r.top as f32 + 0.5,
        ((r.right - r.left) as f32 - 1.0).max(0.0),
        ((r.bottom - r.top) as f32 - 1.0).max(0.0),
    );
    GdipClosePathFigure(path);
}

/// 抗锯齿圆角填充。radius <= 0 时画直角矩形。
pub unsafe fn round_rect_fill(hdc: HDC, r: &RECT, radius: i32, rgb: (u8, u8, u8)) {
    with_graphics(hdc, |g| {
        let mut path: *mut GpPath = ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
            return;
        }
        add_round_rect(path, r, radius);
        let mut brush: *mut GpSolidFill = ptr::null_mut();
        if GdipCreateSolidFill(argb(rgb), &mut brush) == 0 && !brush.is_null() {
            GdipFillPath(g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeletePath(path);
    });
}

/// 抗锯齿圆角描边。
pub unsafe fn round_rect_stroke(hdc: HDC, r: &RECT, radius: i32, rgb: (u8, u8, u8), width: i32) {
    with_graphics(hdc, |g| {
        let mut path: *mut GpPath = ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
            return;
        }
        add_round_rect(path, r, radius);
        let mut pen: *mut GpPen = ptr::null_mut();
        if GdipCreatePen1(argb(rgb), width.max(1) as f32, UnitPixel, &mut pen) == 0 && !pen.is_null() {
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
        GdipDeletePath(path);
    });
}

/// 抗锯齿椭圆填充（圆点 / 图标底）。
pub unsafe fn ellipse_fill(hdc: HDC, r: &RECT, rgb: (u8, u8, u8)) {
    with_graphics(hdc, |g| {
        let mut path: *mut GpPath = ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
            return;
        }
        add_ellipse(path, r);
        let mut brush: *mut GpSolidFill = ptr::null_mut();
        if GdipCreateSolidFill(argb(rgb), &mut brush) == 0 && !brush.is_null() {
            GdipFillPath(g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipDeletePath(path);
    });
}

