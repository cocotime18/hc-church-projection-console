//! 系统「打开文件」对话框（P7-4：添加音频/视频节目）。
//! 安全封装：`hc-console-ui`（forbid unsafe）直接调用 [`pick_file`]；本模块内 unsafe 集中并写 SAFETY 注释。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

/// 「音频文件」过滤器（mp3 / wav / m4a / aac / flac / ogg）。
pub const FILTER_AUDIO: &[(&str, &str)] = &[
    ("音频文件", "*.mp3;*.wav;*.m4a;*.aac;*.flac;*.ogg"),
    ("所有文件", "*.*"),
];

/// 「图片文件」过滤器（png / jpg / jpeg / webp / bmp / gif）。
pub const FILTER_IMAGE: &[(&str, &str)] = &[
    ("图片文件", "*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif"),
    ("所有文件", "*.*"),
];

/// 「视频文件」过滤器（mp4 / mov / webm / mkv / avi / wmv）。
pub const FILTER_VIDEO: &[(&str, &str)] = &[
    ("视频文件", "*.mp4;*.mov;*.webm;*.mkv;*.avi;*.wmv"),
    ("所有文件", "*.*"),
];

/// 「PPT 演示文稿」过滤器（ppt / pptx / pps / ppsx）。
pub const FILTER_PPT: &[(&str, &str)] = &[
    ("PPT 演示文稿", "*.ppt;*.pptx;*.pps;*.ppsx"),
    ("所有文件", "*.*"),
];

/// 模态文件框会阻塞 UI 主线程；期间由后台线程替主循环打心跳，避免 supervisor 3 秒判卡死强杀控制台。
fn keep_beat_during<T>(f: impl FnOnce() -> T) -> T {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let h = std::thread::spawn(move || {
        while !stop2.load(Ordering::Relaxed) {
            hc_base::watch::beat();
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    let out = f();
    stop.store(true, Ordering::Relaxed);
    let _ = h.join();
    hc_base::watch::beat();
    out
}

/// 弹出模态「打开文件」对话框；返回所选文件的绝对路径，取消返回 `None`。
/// `filter`：`[(显示名, 通配符)]`，例如 [`FILTER_AUDIO`]。
pub fn pick_file(title: &str, filter: &[(&str, &str)]) -> Option<PathBuf> {
    // 宽字符缓冲：过滤串 "名称\0模式\0…\0\0"（GetOpenFileNameW 要求双 NUL 结尾）
    let mut filter_w: Vec<u16> = Vec::new();
    for (name, pat) in filter {
        filter_w.extend(name.encode_utf16());
        filter_w.push(0);
        filter_w.extend(pat.encode_utf16());
        filter_w.push(0);
    }
    if filter_w.is_empty() {
        filter_w.extend("所有文件".encode_utf16());
        filter_w.push(0);
        filter_w.extend("*.*".encode_utf16());
        filter_w.push(0);
    }
    filter_w.push(0);
    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut path_buf: Vec<u16> = vec![0u16; 32768]; // 长路径上限

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND::default(),
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(path_buf.as_mut_ptr()),
        nMaxFile: path_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: ofn 所有指针字段指向本函数栈上存活的 NUL 结尾宽字符串缓冲；GetOpenFileNameW
    // 返回 FALSE 表示取消/失败（COMMDLG 错误码 > 0 时也只是失败，这里统一视作取消返回 None）。
    let ok = keep_beat_during(|| unsafe { GetOpenFileNameW(&mut ofn) }).as_bool();
    if !ok {
        return None;
    }
    let len = path_buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&path_buf[..len])))
}

/// 弹出模态「保存文件」对话框；`default_name` 预填文件名（含默认扩展名），取消返回 `None`。
pub fn pick_save_file(title: &str, filter: &[(&str, &str)], default_name: &str) -> Option<PathBuf> {
    let mut filter_w: Vec<u16> = Vec::new();
    for (name, pat) in filter {
        filter_w.extend(name.encode_utf16());
        filter_w.push(0);
        filter_w.extend(pat.encode_utf16());
        filter_w.push(0);
    }
    if filter_w.is_empty() {
        filter_w.extend("所有文件".encode_utf16());
        filter_w.push(0);
        filter_w.extend("*.*".encode_utf16());
        filter_w.push(0);
    }
    filter_w.push(0);
    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut path_buf: Vec<u16> = vec![0u16; 32768];
    for (i, c) in default_name.encode_utf16().enumerate() {
        if i + 1 < path_buf.len() {
            path_buf[i] = c;
        }
    }
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND::default(),
        lpstrFilter: PCWSTR(filter_w.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(path_buf.as_mut_ptr()),
        nMaxFile: path_buf.len() as u32,
        lpstrTitle: PCWSTR(title_w.as_ptr()),
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: ofn 指针字段指向本函数栈上存活的 NUL 结尾宽字符串缓冲；返回 FALSE 视为取消。
    let ok = keep_beat_during(|| unsafe { GetSaveFileNameW(&mut ofn) }).as_bool();
    if !ok {
        return None;
    }
    let len = path_buf.iter().position(|&c| c == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&path_buf[..len])))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_cover_expected_extensions() {
        assert!(FILTER_AUDIO[0].1.contains("mp3") && FILTER_AUDIO[0].1.contains("wav"));
        assert!(FILTER_VIDEO[0].1.contains("mp4") && FILTER_VIDEO[0].1.contains("webm"));
    }
}
