//! 集成测试共用：跨测试文件串行锁（supervisor 是单实例 + 全局 runtime.json，测试必须串行）+ 崩溃兜底杀进程。

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn lock_path() -> PathBuf {
    hc_base::session::session_dir().join("test.lock")
}

pub struct TestLock;

impl Drop for TestLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(lock_path());
    }
}

/// 拿跨测试文件的串行锁（create_new 互斥；超过 60s 视为陈旧锁清掉；最多等 90s）。
/// 2026-12-27 隔离：生产栈可能正开着（单实例互斥体 + 全局 runtime.json 会串进来）→
/// 统一改走测试专用会话目录 + 测试专用互斥体名（须在第一次 session_dir() 之前设置，故放这里）。
pub fn acquire_lock() -> TestLock {
    if std::env::var_os("HC_SESSION_DIR").is_none() {
        let dir = std::env::temp_dir().join("hc-v11-test-session");
        let _ = std::fs::create_dir_all(&dir);
        std::env::set_var("HC_SESSION_DIR", &dir);
    }
    if std::env::var_os("HC_SUPERVISOR_MUTEX").is_none() {
        std::env::set_var("HC_SUPERVISOR_MUTEX", "Local\\HCConsoleSupervisor_v11_test");
    }
    let p = lock_path();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .is_ok()
        {
            return TestLock;
        }
        if let Ok(md) = std::fs::metadata(&p) {
            if let Ok(m) = md.modified() {
                if m.elapsed().map(|d| d.as_secs() > 60).unwrap_or(false) {
                    let _ = std::fs::remove_file(&p);
                    continue;
                }
            }
        }
        if Instant::now() >= deadline {
            panic!("等 hc-supervisor 测试锁超时");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn taskkill(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// 兜底清理：测试 panic 时也把 supervisor 及其子进程杀掉，避免残留进程卡住后续测试。
pub struct KillGuard {
    pids: Vec<u32>,
}

impl KillGuard {
    pub fn new(pid: u32) -> KillGuard {
        KillGuard { pids: vec![pid] }
    }
    pub fn disarm(&mut self) {
        self.pids.clear();
    }
}

impl Drop for KillGuard {
    fn drop(&mut self) {
        // 先按 runtime.json 杀子进程（core 等），再杀 supervisor 本体
        let rt = hc_base::runtime::runtime_json_path();
        if let Ok(raw) = std::fs::read(&rt) {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) {
                if let Some(ch) = v["children"].as_object() {
                    for (_, pid) in ch {
                        if let Some(pid) = pid.as_u64() {
                            taskkill(pid as u32);
                        }
                    }
                }
            }
        }
        for &pid in self.pids.iter().rev() {
            taskkill(pid);
        }
    }
}
