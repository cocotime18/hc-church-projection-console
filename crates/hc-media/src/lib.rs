//! Media Foundation 视频 + WASAPI 音频 + 背景音乐（P5-10 首版视频/音频；P6-3 `bgm::BgmPlayer` 背景音乐与闪避）
//! 规格：docs/03-模块接口.md §1.7；播放规则见 docs/06 §3。
//!
//! - `video::VideoPlayer`：MF `IMFSourceReader` 解码（RGB32 软解 / Video Processor MFT 缩放）→
//!   解码线程自带播放时钟，按帧 pts 定时发布最新一帧（`take_frame` 取走，不积压）；
//! - `audio::AudioPlayer`：MF `IMFSourceReader` 解码为混音格式 PCM → WASAPI 共享模式渲染线程出声。
#![allow(unsafe_code)] // SAFETY: 本 crate 是系统封装层，unsafe 处必须写 // SAFETY: 注释（见 docs/03 §6）

pub mod audio;
pub mod bgm;
pub mod mic;
pub mod video;

pub use audio::AudioPlayer;
pub use bgm::{BgmPlayer, BgmSmartMode, BgmState, BgmTrack};
pub use mic::MicDetector;
pub use video::{
    frame_blank_kind, save_image_thumbnail, save_thumbnail, save_thumbnail_v2, thumb_is_usable,
    ThumbInfo, VideoFrame, VideoPlayer,
};
// 远程源判定（在线直链 http/https）
pub use is_remote_source as media_source_is_remote;

use std::sync::OnceLock;

/// 播放器事件（docs/03 §1.7）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaEvent {
    FirstFrame,
    Ended,
    Error(String),
}

/// 协议版本（与 hc-base::config::API_VERSION 保持一致）
pub const CRATE_READY: bool = true;

/// 进程级 `MFStartup` 只做一次（MF 自身带引用计数，保留到进程退出）。
pub(crate) fn mf_started() -> Result<(), String> {
    static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
    STARTED
        .get_or_init(|| {
            // SAFETY: MFStartup 无前置条件；成功后整个进程生命周期内不调用 MFShutdown。
            unsafe {
                windows::Win32::Media::MediaFoundation::MFStartup(
                    windows::Win32::Media::MediaFoundation::MF_VERSION,
                    windows::Win32::Media::MediaFoundation::MFSTARTUP_FULL,
                )
            }
            .map_err(|e| format!("MFStartup: {e}"))
        })
        .clone()
}

/// 是否 http/https 远程源（在线直链）。
pub fn is_remote_source(src: &str) -> bool {
    let s = src.trim();
    let l = s.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// 把本地路径转成以 NUL 结尾的宽字符串（去掉 canonicalize 的 `\\?\` 前缀）。
pub(crate) fn path_wide(path: &std::path::Path) -> Result<Vec<u16>, String> {
    let abs = std::fs::canonicalize(path)
        .map_err(|e| format!("找不到媒体文件 {}: {e}", path.display()))?;
    let s = abs.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    Ok(s.encode_utf16().chain(std::iter::once(0)).collect())
}

/// 媒体源（本地路径或 http/https 直链）→ NUL 结尾宽字符串，供 `MFCreateSourceReaderFromURL` 使用。
/// Media Foundation 的 Source Reader 原生支持 http/https 渐进下载（需服务端支持 Range）。
pub(crate) fn source_wide(src: &str) -> Result<Vec<u16>, String> {
    let s = src.trim();
    if s.is_empty() {
        return Err("媒体源为空".into());
    }
    if is_remote_source(s) {
        // 仅接受 http/https，且不允许内嵌 NUL
        if s.contains('\0') {
            return Err("媒体地址非法".into());
        }
        let url = s.split_whitespace().next().unwrap_or(s);
        return Ok(url.encode_utf16().chain(std::iter::once(0)).collect());
    }
    path_wide(std::path::Path::new(s))
}

/// 读 PROPVARIANT（VT_I8/VT_UI8 等）为 u64；失败返回 None。
pub(crate) fn prop_u64(pv: &windows::core::PROPVARIANT) -> Option<u64> {
    // SAFETY: pv 是有效的 PROPVARIANT 引用。
    unsafe {
        windows::Win32::System::Com::StructuredStorage::PropVariantToUInt64(pv as *const _).ok()
    }
}
