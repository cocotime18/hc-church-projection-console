//! 应用身份与端口默认值（单一来源，见 docs/03 §1.1）。

pub const APP_NAME: &str = "HC投影控制台";
pub const APP_VERSION: &str = "1.1.0";
/// 跨进程 IPC 协议版本（与 hc-ipc 一致）。
pub const API_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub api: u16,
    pub lan: u16,
    pub guest: u16,
}

/// 默认沿用旧版端口（docs/07 §9）。
pub const DEFAULT_PORTS: Ports = Ports {
    api: 7790,
    lan: 9790,
    guest: 9774,
};
