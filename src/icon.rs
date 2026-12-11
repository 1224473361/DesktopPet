//! 从内嵌的 32bpp DIB 创建 HICON（窗口图标 + 托盘图标），零外部文件依赖。
use windows_sys::Win32::Foundation::BOOL;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, HICON, LR_DEFAULTCOLOR,
};

// 由 tools/build_icon.py 从 resource-webm/favicon.ico 转换而来（64x64, 32bpp BGRA DIB）
const ICON_DIB: &[u8] = include_bytes!("icon.dib");

/// 创建一个 64x64 图标句柄（调用方负责在退出时 DestroyIcon）。
pub fn create() -> HICON {
    unsafe {
        // fIcon=TRUE, dwVer=0x00030000 (3.0), 目标尺寸 64x64
        CreateIconFromResourceEx(
            ICON_DIB.as_ptr(),
            ICON_DIB.len() as u32,
            1 as BOOL,
            0x00030000,
            64,
            64,
            LR_DEFAULTCOLOR,
        )
    }
}
