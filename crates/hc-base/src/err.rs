//! 统一错误类型（docs/03 §1.1 `err`）。

use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum HcError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("version mismatch: {0}")]
    Version(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("ipc: {0}")]
    Ipc(String),
    #[error("timeout: {0}")]
    Timeout(String),
}

impl HcError {
    pub fn io_at(path: &Path, e: std::io::Error) -> Self {
        HcError::Io(std::io::Error::new(
            e.kind(),
            format!("{}: {e}", path.display()),
        ))
    }

    pub fn json_at(path: &Path, e: serde_json::Error) -> Self {
        HcError::Invalid(format!("{}: {e}", path.display()))
    }
}

pub type Result<T> = std::result::Result<T, HcError>;
