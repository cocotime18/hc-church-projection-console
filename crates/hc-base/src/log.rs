//! 轻量滚动日志（docs/03 §1.1 `log`）：`logs/<role>.log`，单份 2 MB，滚动 5 份。
//! 行格式：`2026-12-19 15:00:00 [role] INFO 消息`（线程安全）。

use crate::err::{HcError, Result};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const KEEP: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN ",
            Level::Info => "INFO ",
            Level::Debug => "DEBUG",
        }
    }

    pub fn parse(s: &str) -> Level {
        match s.to_ascii_lowercase().as_str() {
            "error" => Level::Error,
            "warn" | "warning" => Level::Warn,
            "debug" => Level::Debug,
            _ => Level::Info,
        }
    }
}

struct Logger {
    role: String,
    path: PathBuf,
    level: Level,
    file: Option<File>,
}

static LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();

pub fn init(role: &str, logs_dir: &Path, level: Level) -> Result<()> {
    std::fs::create_dir_all(logs_dir).map_err(|e| HcError::io_at(logs_dir, e))?;
    let path = logs_dir.join(format!("{role}.log"));
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    let _ = LOGGER.get_or_init(|| {
        Mutex::new(Logger {
            role: role.to_string(),
            path,
            level,
            file,
        })
    });
    Ok(())
}

fn timestamp() -> String {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

pub fn log(level: Level, msg: &str) {
    let Some(lock) = LOGGER.get() else { return };
    let Ok(mut lg) = lock.lock() else { return };
    if level > lg.level {
        return;
    }
    let line = format!("{} [{}] {} {}\n", timestamp(), lg.role, level.label(), msg);
    if let Some(f) = lg.file.as_mut() {
        let _ = f.write_all(line.as_bytes());
    }
    roll_if_needed(&mut lg);
}

fn roll_if_needed(lg: &mut Logger) {
    let too_big = std::fs::metadata(&lg.path)
        .map(|m| m.len() > MAX_BYTES)
        .unwrap_or(false);
    if !too_big {
        return;
    }
    lg.file = None;
    let base = lg.path.clone();
    let _ = std::fs::remove_file(format!("{}.{KEEP}", base.display()));
    for i in (1..KEEP).rev() {
        let from = format!("{}.{i}", base.display());
        let to = format!("{}.{}", base.display(), i + 1);
        let _ = std::fs::rename(from, to);
    }
    let _ = std::fs::rename(&base, format!("{}.1", base.display()));
    lg.file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&base)
        .ok();
}

#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Info, &format!($($arg)*)) };
}

#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Warn, &format!($($arg)*)) };
}

#[macro_export]
macro_rules! error {
    ($($arg:tt)*) => { $crate::log::log($crate::log::Level::Error, &format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_parse_and_order() {
        assert!(Level::Error < Level::Warn);
        assert!(Level::Warn < Level::Info);
        assert!(Level::Info < Level::Debug);
        assert_eq!(Level::parse("debug"), Level::Debug);
    }
}
