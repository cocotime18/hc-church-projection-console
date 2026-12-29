//! 多显示器枚举（P9-6 PPT 放映选屏用）。
#![allow(unsafe_code)]

use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    pub index: usize,
    pub label: String,
    pub primary: bool,
    /// 虚拟桌面物理像素坐标
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// 枚举当前会话的全部显示器（按系统枚举顺序，0 起）。
pub fn list_monitors() -> Vec<MonitorInfo> {
    struct Ctx {
        out: Vec<MonitorInfo>,
    }
    unsafe extern "system" fn cb(hmon: HMONITOR, _hdc: HDC, _rc: *mut RECT, lp: LPARAM) -> BOOL {
        // SAFETY: lp 指向调用栈上的 Ctx，回调期间存活。
        let ctx = unsafe { &mut *(lp.0 as *mut Ctx) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            let r = mi.rcMonitor;
            let w = (r.right - r.left).max(0);
            let h = (r.bottom - r.top).max(0);
            let idx = ctx.out.len();
            // MONITORINFOF_PRIMARY = 1
            let primary = (mi.dwFlags & 1) != 0;
            ctx.out.push(MonitorInfo {
                index: idx,
                label: format!("屏幕 {}（{}×{}）", idx + 1, w, h),
                primary,
                x: r.left,
                y: r.top,
                width: w,
                height: h,
            });
        }
        BOOL(1)
    }
    let mut ctx = Ctx { out: Vec::new() };
    // SAFETY: 回调与 lp 在调用期间均有效。
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(cb),
            LPARAM(&mut ctx as *mut Ctx as isize),
        );
    }
    ctx.out
}

/// 给 `ppt_server.ps1` 的 `start` 计算目标屏参数：主屏返回 None；副屏带 COM 点坐标（96dpi×0.75）
/// 与物理像素 `physical`（SetWindowPos 用）。
pub fn ppt_target_for(m: &MonitorInfo) -> Option<serde_json::Value> {
    if m.primary {
        return None;
    }
    Some(serde_json::json!({
        "left": (m.x as f64 * 0.75).round() as i64,
        "top": (m.y as f64 * 0.75).round() as i64,
        "width": (m.width as f64 * 0.75).round() as i64,
        "height": (m.height as f64 * 0.75).round() as i64,
        "physical": { "left": m.x, "top": m.y, "width": m.width, "height": m.height }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppt_target_only_for_secondary() {
        let p = MonitorInfo {
            index: 0,
            label: "主".into(),
            primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        assert!(ppt_target_for(&p).is_none());
        let s = MonitorInfo {
            index: 1,
            label: "副".into(),
            primary: false,
            x: 1920,
            y: 0,
            width: 3840,
            height: 2160,
        };
        let v = ppt_target_for(&s).unwrap();
        assert_eq!(v["left"], 1440);
        assert_eq!(v["physical"]["width"], 3840);
    }
}
