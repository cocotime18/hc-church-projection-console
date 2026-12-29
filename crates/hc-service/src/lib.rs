//! 本地 HTTP API (7780) + 提词器 LAN (9780) + 来宾 (9764)
//! 规格：docs/03-模块接口.md；施工任务见 docs/01-施工图.md 与根目录 STATUS.md。
#![forbid(unsafe_code)]

pub mod api;
pub mod guest;
pub mod lan;

pub use api::{start_api, ApiCtx, CoreLink, API_HOST, API_PORT};
pub use guest::{start_guest, GuestConfig, GUEST_PORT};
pub use lan::{start_lan, start_lan_pair, start_lan_pair_handle, LanConfig, LanHandle, LAN_PORT};

/// 协议版本（与 hc-base::config::API_VERSION 保持一致）
pub const CRATE_READY: bool = true;
