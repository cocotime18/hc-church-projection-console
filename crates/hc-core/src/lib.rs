//! 唯一状态机 AppCore：命令 / 事件 / 撤销 / 模板引擎（docs/03 §1.5）
//! 施工任务：docs/01 的 P2-1 ~ P2-6（P2-7 资料库命令待 hc-library 就绪）。
#![forbid(unsafe_code)]

pub mod core;
pub mod events;

pub use core::{AppCore, Cmd, StateSnapshot, StyleTarget};
pub use events::Event;
