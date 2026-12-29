//! 运行时会话目录（心跳文件 / runtime.json / 退出请求）。
//!
//! 解析顺序（结果缓存）：
//! 1. 环境变量 `HC_SESSION_DIR`（非空优先，便于测试/部署注入）；
//! 2. `hc.paths.json` 发现的数据根目录下 `runtime/`（正本随工程落在 D 盘，避免把运行时文件写进系统临时目录 C: TEMP）；
//! 3. 回退系统临时目录 `hc-console-v11`（旧行为，数据根不可写/未配置时兜底）。
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const FALLBACK_SUB: &str = "hc-console-v11";

static SESSION_DIR: OnceLock<PathBuf> = OnceLock::new();

fn resolve() -> PathBuf {
    if let Some(d) = std::env::var_os("HC_SESSION_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(p) = crate::paths::Paths::discover() {
        let data = p.data_root.join("runtime");
        if std::fs::create_dir_all(&data).is_ok() {
            return data;
        }
    }
    std::env::temp_dir().join(FALLBACK_SUB)
}

/// 运行时会话目录（缓存后返回静态引用）。
pub fn session_dir() -> &'static PathBuf {
    SESSION_DIR.get_or_init(resolve)
}

/// `runtime.json` 路径（supervisor 写入，子进程重连读取）。
pub fn runtime_json_path() -> PathBuf {
    session_dir().join("runtime.json")
}

/// 某角色的心跳文件路径。
pub fn hb_file_for(dir: &Path, role: &str) -> PathBuf {
    dir.join(format!("hb-{role}.txt"))
}
