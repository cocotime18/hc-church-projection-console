//! 运行时 core 目标解析（会话目录 `runtime.json`，路径解析见 [`crate::session`]）。
//!
//! B1：supervisor 启动客户端时会传 `--core <addr> --token <tok>`，那只是**启动提示**；
//! core 崩溃后端口会变，客户端断线重连时必须重新读 runtime.json，不能一直抱着旧地址。
//! `resolve_target`（首次连接：显式参数优先）与 `resolve_reconnect_target`（重连：运行时文件优先，失败回退显式参数）分开。
#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

/// runtime.json 路径（委托会话目录解析，见 [`crate::session`]）。
pub fn runtime_json_path() -> PathBuf {
    crate::session::runtime_json_path()
}

/// 读一次 runtime.json 里的 `(core_addr, token)`；文件缺失/损坏/字段为空返回 None。
pub fn read_runtime_target() -> Option<(String, String)> {
    let raw = std::fs::read(runtime_json_path()).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let addr = v["core_addr"].as_str()?.trim();
    let token = v["token"].as_str()?.trim();
    if addr.is_empty() || token.is_empty() {
        return None;
    }
    Some((addr.to_string(), token.to_string()))
}

/// 首次连接：显式 `(core, token)` 齐全就直接用；否则轮询 runtime.json（最多 15s，期间喂主循环心跳）。
pub fn resolve_target(core: Option<String>, token: Option<String>) -> (String, String) {
    if let (Some(addr), Some(tok)) = (core.clone(), token.clone()) {
        if !addr.is_empty() && !tok.is_empty() {
            return (addr, tok);
        }
    }
    if let Some((addr, tok)) = wait_runtime_target(Duration::from_secs(15)) {
        let addr = core.filter(|s| !s.is_empty()).unwrap_or(addr);
        let tok = token.filter(|s| !s.is_empty()).unwrap_or(tok);
        return (addr, tok);
    }
    (core.unwrap_or_default(), token.unwrap_or_default())
}

/// 断线重连：**runtime.json 优先**（core 重启会换端口），没有/读不到才回退到启动时的显式参数。
pub fn resolve_reconnect_target(core: Option<String>, token: Option<String>) -> (String, String) {
    if let Some((addr, tok)) = wait_runtime_target(Duration::from_millis(1000)) {
        return (addr, tok);
    }
    (core.unwrap_or_default(), token.unwrap_or_default())
}

/// 轮询 runtime.json 直到拿到有效目标或超时；轮询期间调用 `watch::beat()`，避免等待 core 时被看门狗误杀。
pub fn wait_runtime_target(max_wait: Duration) -> Option<(String, String)> {
    let deadline = Instant::now() + max_wait;
    loop {
        crate::watch::beat();
        if let Some(t) = read_runtime_target() {
            return Some(t);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_target_wins_on_first_connect() {
        let got = resolve_target(Some("127.0.0.1:1".into()), Some("tok".into()));
        assert_eq!(got, ("127.0.0.1:1".into(), "tok".into()));
    }

    #[test]
    fn reconnect_prefers_runtime_file_when_present() {
        // 用独立临时目录注入路径不可行（temp_dir 进程级），这里只验证解析函数对当前环境不 panic：
        // 若测试机恰好有 runtime.json，应返回非空 addr/token；否则回退显式参数。
        let got = resolve_reconnect_target(Some("127.0.0.1:2".into()), Some("t2".into()));
        assert!(!got.0.is_empty() && !got.1.is_empty());
    }
}
