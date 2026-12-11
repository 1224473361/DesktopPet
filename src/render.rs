//! 透明分层窗口渲染：RGBA 帧 -> 32bpp DIB -> UpdateLayeredWindow
use std::ffi::c_void;
use std::mem::size_of;

use windows_sys::Win32::Foundation::{HANDLE, HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS,
    HDC, HGDIOBJ, HBITMAP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, UpdateLayeredWindow, ULW_ALPHA};

/// 分层窗口绘制器：维护一块与窗口同尺寸的 DIB，逐帧拷贝 RGBA 并用 ULW 上屏。
pub struct LayeredRenderer {
    hwnd: HWND,
    hdc_mem: HDC,
    hbm: HBITMAP,
    hbm_old: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
    stride: usize,
}

impl LayeredRenderer {
    pub fn new(hwnd: HWND, width: i32, height: i32) -> Option<Self> {
        unsafe {
            let screen_dc = GetDC(hwnd);
            if screen_dc.is_null() {
                return None;
            }
            let hdc_mem = CreateCompatibleDC(screen_dc);
            if hdc_mem.is_null() {
                ReleaseDC(hwnd, screen_dc);
                return None;
            }

            let stride = ((width * 32 + 31) / 32) * 4;
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            let header: &mut BITMAPINFOHEADER = &mut bmi.bmiHeader;
            header.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            header.biWidth = width;
            header.biHeight = height; // 正高度 = 自底向上 DIB
            header.biPlanes = 1;
            header.biBitCount = 32;
            header.biCompression = BI_RGB;
            header.biSizeImage = (stride * height) as u32;

            let mut bits: *mut c_void = std::ptr::null_mut();
            let hbm = CreateDIBSection(
                hdc_mem,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut() as HANDLE,
                0,
            );
            if hbm.is_null() || bits.is_null() {
                DeleteDC(hdc_mem);
                ReleaseDC(hwnd, screen_dc);
                return None;
            }
            let hbm_old = SelectObject(hdc_mem, hbm as HGDIOBJ);
            ReleaseDC(hwnd, screen_dc);

            Some(LayeredRenderer {
                hwnd,
                hdc_mem,
                hbm,
                hbm_old,
                bits: bits as *mut u8,
                width,
                height,
                stride: stride as usize,
            })
        }
    }

    /// 用一帧 RGBA（顶行优先）更新窗口。
    pub fn draw(&mut self, rgba: &[u8], src_w: u32, src_h: u32) {
        let need = src_w as usize * src_h as usize * 4;
        if rgba.len() < need || src_w == 0 || src_h == 0 {
            return;
        }
        unsafe {
            std::ptr::write_bytes(self.bits, 0, self.stride * self.height as usize);

            // DIB 自底向上：源第 sy 行 -> 目标第 y 行（sy = height-1-y）
            for y in 0..self.height as u32 {
                let sy = self.height as u32 - 1 - y;
                if sy >= src_h {
                    continue;
                }
                let src_row = &rgba[sy as usize * src_w as usize * 4..];
                let dst = self.bits.add(y as usize * self.stride);
                let cols = (src_w as i32).min(self.width).max(0) as usize;
                for x in 0..cols {
                    let s = x * 4;
                    let d = x * 4;
                    let a = src_row[s + 3] as u32;
                    // UpdateLayeredWindow + AC_SRC_ALPHA 要求源像素 RGB 为预乘 alpha：
                    // 必须 RGB = RGB * A / 255，否则透明区的白底会被当作不透明显示。
                    *dst.add(d) = ((src_row[s + 2] as u32 * a) / 255) as u8; // B
                    *dst.add(d + 1) = ((src_row[s + 1] as u32 * a) / 255) as u8; // G
                    *dst.add(d + 2) = ((src_row[s] as u32 * a) / 255) as u8; // R
                    *dst.add(d + 3) = a as u8; // A
                }
            }

            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: self.width,
                cy: self.height,
            };
            // 微软 API 规定：hdcDst 为 NULL 时，pptDst 必须提供屏幕坐标。
            // 之前两个都传 NULL 导致上屏失败、窗口全透明。这里取当前窗口位置传入。
            let mut rc: windows_sys::Win32::Foundation::RECT = std::mem::zeroed();
            GetWindowRect(self.hwnd, &mut rc);
            let pt_dst = POINT { x: rc.left, y: rc.top };
            UpdateLayeredWindow(
                self.hwnd,
                std::ptr::null_mut(),
                &pt_dst,
                &size,
                self.hdc_mem,
                &pt_src,
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }
}

impl Drop for LayeredRenderer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.hdc_mem, self.hbm_old);
            DeleteObject(self.hbm as HGDIOBJ);
            DeleteDC(self.hdc_mem);
        }
    }
}
