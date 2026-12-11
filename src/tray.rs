//! 系统托盘图标与菜单
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{HICON, WM_USER};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};

pub const TRAY_CALLBACK: u32 = WM_USER + 1;
const TRAY_ID: u32 = 1;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn build_nid(hwnd: HWND, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = TRAY_CALLBACK;
    nid.hIcon = icon;
    let t = wide(tip);
    let n = t.len().min(nid.szTip.len());
    nid.szTip[..n].copy_from_slice(&t[..n]);
    nid
}

pub fn add(hwnd: HWND, icon: HICON) -> bool {
    let nid = build_nid(hwnd, icon, "桌面宠物");
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 }
}

pub fn modify(hwnd: HWND, icon: HICON, tip: &str) -> bool {
    let nid = build_nid(hwnd, icon, tip);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) != 0 }
}

pub fn remove(hwnd: HWND) {
    let nid = build_nid(hwnd, std::ptr::null_mut(), "");
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}
