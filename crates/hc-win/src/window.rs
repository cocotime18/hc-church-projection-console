//! 投影窗 Win32 稳定性封装（B4）：置顶 / 跳过任务栏 / 不抢焦点 / 点击穿透 / 分层 alpha 自愈 / 无边框切换。
//! 规格：docs/06 §2（旧版踩过「Windows 会把分层窗口 alpha 打回 0」的坑，tick_heal 每秒归位 255）。
#![allow(unsafe_code)]

use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    GetLayeredWindowAttributes, GetWindowLongW, SetLayeredWindowAttributes, SetWindowLongW,
    SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST,
    LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_SHOW, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WINDOW_STYLE, WS_EX_APPWINDOW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_OVERLAPPEDWINDOW,
    WS_POPUP, WS_VISIBLE,
};

fn hw(hwnd: isize) -> HWND {
    HWND(hwnd as *mut core::ffi::c_void)
}

/// 置顶 / 取消置顶（不移动、不改尺寸、不抢焦点）。
pub fn set_topmost(hwnd: isize, on: bool) {
    // SAFETY: hwnd 由调用方保证为存活窗口；只改 Z 序。
    unsafe {
        let _ = SetWindowPos(
            hw(hwnd),
            if on { HWND_TOPMOST } else { HWND_NOTOPMOST },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// 取消置顶后压到 Z 序最底（不抢焦点、不改位置/尺寸）：PPT 放映时投影窗让位，不盖住原生放映窗。
pub fn lower_window(hwnd: isize) {
    // SAFETY: hwnd 由调用方保证为存活窗口；只改 Z 序。
    unsafe {
        let _ = SetWindowPos(
            hw(hwnd),
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// 切换任务栏显示（旧版 skip_taskbar：投影窗不上任务栏）。
pub fn set_skip_taskbar(hwnd: isize, on: bool) {
    // SAFETY: hwnd 为存活窗口；改扩展样式后刷新框架。
    unsafe {
        let ex = GetWindowLongW(hw(hwnd), GWL_EXSTYLE) as u32;
        let new = if on {
            (ex | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0
        } else {
            (ex & !WS_EX_TOOLWINDOW.0) | WS_EX_APPWINDOW.0
        };
        SetWindowLongW(hw(hwnd), GWL_EXSTYLE, new as i32);
        let _ = SetWindowPos(
            hw(hwnd),
            HWND::default(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// 设置分层窗口 alpha（255=不透明）；同时确保 WS_EX_LAYERED 已置上。
pub fn set_layered_alpha(hwnd: isize, alpha: u8) {
    // SAFETY: hwnd 为存活窗口；SetLayeredWindowAttributes 在已置 WS_EX_LAYERED 后有效。
    unsafe {
        let ex = GetWindowLongW(hw(hwnd), GWL_EXSTYLE) as u32;
        if ex & WS_EX_LAYERED.0 == 0 {
            SetWindowLongW(hw(hwnd), GWL_EXSTYLE, (ex | WS_EX_LAYERED.0) as i32);
        }
        let _ = SetLayeredWindowAttributes(hw(hwnd), COLORREF(0), alpha, LWA_ALPHA);
    }
}

/// 读当前分层 alpha（非分层窗口/失败 → None）。
pub fn layered_alpha(hwnd: isize) -> Option<u8> {
    let mut alpha: u8 = 0;
    // SAFETY: 输出指针指向本地变量；窗口句柄由调用方保证有效。
    unsafe {
        GetLayeredWindowAttributes(hw(hwnd), None, Some(&mut alpha), None)
            .ok()
            .map(|_| alpha)
    }
}

/// 每秒自愈：分层 alpha 被系统打回 0（或非 255）就改回 255；返回是否修复过。
pub fn tick_heal(hwnd: isize, want_alpha: u8) -> bool {
    match layered_alpha(hwnd) {
        Some(a) if a == want_alpha => false,
        _ => {
            set_layered_alpha(hwnd, want_alpha);
            true
        }
    }
}

/// 点击穿透 + 不进焦点（全屏投影用）：WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE。
pub fn set_click_through(hwnd: isize, on: bool) {
    // SAFETY: hwnd 为存活窗口；只改扩展样式并重置 alpha=255。
    unsafe {
        let ex = GetWindowLongW(hw(hwnd), GWL_EXSTYLE) as u32;
        let mut new = ex | WS_EX_LAYERED.0;
        if on {
            new |= WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0;
        } else {
            new &= !WS_EX_TRANSPARENT.0;
            new &= !WS_EX_NOACTIVATE.0;
        }
        SetWindowLongW(hw(hwnd), GWL_EXSTYLE, new as i32);
        let _ = SetLayeredWindowAttributes(hw(hwnd), COLORREF(0), 255, LWA_ALPHA);
        let _ = SetWindowPos(
            hw(hwnd),
            HWND::default(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// 显示但不抢前台焦点（旧版 showInactive）。
pub fn show_no_activate(hwnd: isize) {
    // SAFETY: hwnd 为存活窗口。
    unsafe {
        let _ = ShowWindow(hw(hwnd), SW_SHOWNOACTIVATE);
    }
}

/// 显示并允许激活（窗口化拖动用）。
pub fn show_activate(hwnd: isize) {
    // SAFETY: hwnd 为存活窗口。
    unsafe {
        let _ = ShowWindow(hw(hwnd), SW_SHOW);
    }
}

/// 切换带边框窗口 / 无边框弹窗（旧版单屏窗口化 1120×660 带边框；多屏全屏 WS_POPUP）。
pub fn set_framed(hwnd: isize, framed: bool) {
    // SAFETY: hwnd 为存活窗口；改样式后发 SWP_FRAMECHANGED 让系统重算边框。
    unsafe {
        let style = GetWindowLongW(hw(hwnd), GWL_STYLE) as u32;
        let new = if framed {
            (style & !WS_POPUP.0) | WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0
        } else {
            (style & !WS_OVERLAPPEDWINDOW.0) | WS_POPUP.0 | WS_VISIBLE.0
        };
        SetWindowLongW(hw(hwnd), GWL_STYLE, new as i32);
        let _ = SetWindowPos(
            hw(hwnd),
            HWND::default(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// 强制设置窗口位置与尺寸并显示（不激活）。
pub fn place_window(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
    // SAFETY: hwnd 为存活窗口。
    unsafe {
        let _ = SetWindowPos(
            hw(hwnd),
            HWND::default(),
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// 隐藏窗口。
pub fn hide_window(hwnd: isize) {
    // SAFETY: hwnd 为存活窗口。
    unsafe {
        let _ = ShowWindow(hw(hwnd), windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
    }
}

/// 改窗口标题。
pub fn set_title(hwnd: isize, title: &str) {
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: 宽字符串以 NUL 结尾且在调用期间存活。
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(
            hw(hwnd),
            windows::core::PCWSTR(wide.as_ptr()),
        );
    }
}

/// 当前窗口扩展样式是否带 WS_EX_LAYERED（诊断/测试用）。
pub fn is_layered(hwnd: isize) -> bool {
    // SAFETY: hwnd 为存活窗口。
    let ex = unsafe { GetWindowLongW(hw(hwnd), GWL_EXSTYLE) as u32 };
    ex & WS_EX_LAYERED.0 != 0
}

/// 清掉任务栏/激活样式常量引用，避免未使用导入警告（仅编译期）。
#[allow(dead_code)]
const _: WINDOW_STYLE = WINDOW_STYLE(0);
#[allow(dead_code)]
const _: WINDOW_EX_STYLE = WINDOW_EX_STYLE(0);
