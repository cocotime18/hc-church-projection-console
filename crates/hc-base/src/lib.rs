//! 地基：路径 / 原子写 / 日志 / 错误 / ID / 配置常量（无内部依赖）
//! 规格：docs/03-模块接口.md §1.1；施工任务 docs/01 的 P0-3。
#![forbid(unsafe_code)]

pub mod config;
pub mod err;
pub mod fsx;
pub mod ids;
pub mod log;
pub mod paths;
pub mod runtime;
pub mod session;
pub mod time;
pub mod watch;

pub use err::{HcError, Result};
