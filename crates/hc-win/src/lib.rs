//! Win32 窗口基座：DPI / 多屏 / 分层 / 热键 / 剪贴板 / 文件框 / 单实例
//! 规格：docs/03-模块接口.md；施工任务见 docs/01-施工图.md 与根目录 STATUS.md。
#![allow(unsafe_code)] // SAFETY: 本 crate 是系统封装层，unsafe 处必须写 // SAFETY: 注释（见 docs/03 §6）

pub mod clipboard;
pub mod dialog;
pub mod hotkey;
pub mod monitor;
pub mod window;

/// 协议版本（与 hc-base::config::API_VERSION 保持一致）
pub const CRATE_READY: bool = true;
