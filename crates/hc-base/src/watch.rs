//! P10-3 进程看门狗（D7/D9/D10）：
//! - 子进程（console-ui/display/media/service，core 也可）每 300ms 写 `HC_HEARTBEAT_FILE` 时间戳；
//!   supervisor 3s 没看到更新即判卡死，强杀并重启（D7）。
//! - supervisor 每 300ms 写 `HC_SUPERVISOR_HB`；子进程发现 1.5s 没更新（supervisor 被强杀）就自行退出（D10）。
//! - 控制台主窗正常关闭时写 `HC_QUIT_REQUEST`，supervisor 看到后统一清理退出（D9）。
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// 主循环最近一次调用 [`beat`] 的 Unix 毫秒时间戳（B2：心跳必须由主循环打点）。
/// 独立心跳线程只负责把「主循环还活着」转写成文件，主循环停摆 >3s 后它也不再刷新文件，supervisor 才能判卡死。
static MAIN_BEAT_MS: AtomicU64 = AtomicU64::new(0);

/// 主循环每拍/每帧调用一次（UI `update`、display 主循环、media/IPC/service 事件循环、core accept 循环）。
pub fn beat() {
    let now = crate::ids::now_ms();
    MAIN_BEAT_MS.store(now.max(1) as u64, Ordering::SeqCst);
}

/// 当前主循环心跳时间戳（测试/诊断用）。
pub fn main_beat_ms() -> u64 {
    MAIN_BEAT_MS.load(Ordering::SeqCst)
}

/// B2 演练钩子（仅 debug 构建生效）：在某角色主循环里模拟「主循环卡死、心跳线程还活着」。
/// 环境变量：`HC_TEST_STALL_ROLE=<role>`、`HC_TEST_STALL_MS=<毫秒>`、可选 `HC_TEST_STALL_FILE=<已有则不再卡>`。
#[cfg(debug_assertions)]
pub fn maybe_test_stall(role: &str) {
    use std::sync::atomic::AtomicBool;
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Ordering::SeqCst) {
        return;
    }
    let want = std::env::var("HC_TEST_STALL_ROLE").unwrap_or_default();
    if want != role {
        DONE.store(true, Ordering::SeqCst);
        return;
    }
    let ms = std::env::var("HC_TEST_STALL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    if ms == 0 {
        DONE.store(true, Ordering::SeqCst);
        return;
    }
    if let Ok(marker) = std::env::var("HC_TEST_STALL_FILE") {
        // 用 create_new 抢占：第一次卡死时生成标记；被 supervisor 重启后的新进程看到文件已存在就不再卡
        if std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
            .is_err()
        {
            DONE.store(true, Ordering::SeqCst);
            return;
        }
    }
    if !DONE.swap(true, Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(ms.min(60_000)));
    }
}

/// release 构建无演练钩子。
#[cfg(not(debug_assertions))]
pub fn maybe_test_stall(_role: &str) {}

/// 心跳线程这一拍要不要写文件：只有主循环时间戳相对上次写盘发生了变化才写。
fn should_write_heartbeat(last_seen: u64, current: u64) -> Option<u64> {
    if current != 0 && current != last_seen {
        Some(current)
    } else {
        None
    }
}

/// 子进程心跳写入间隔（ms）。
pub const HB_INTERVAL_MS: u64 = 300;
/// supervisor 判定子进程卡死的超时（ms）。
pub const CLIENT_STALE_MS: u64 = 3000;
/// 子进程判定 supervisor 已消失的超时（ms）。
pub const SUPERVISOR_STALE_MS: u64 = 1500;

pub fn session_dir() -> PathBuf {
    crate::session::session_dir().clone()
}

pub fn hb_file_for(dir: &Path, role: &str) -> PathBuf {
    crate::session::hb_file_for(dir, role)
}

/// 累计心跳写盘失败次数（诊断用；写盘失败不再被静默吞掉）。
static WRITE_FAILS: AtomicU64 = AtomicU64::new(0);

/// 最近一次写盘失败的累计次数（连续成功即清零）。
pub fn heartbeat_write_fails() -> u64 {
    WRITE_FAILS.load(Ordering::SeqCst)
}

/// 写心跳文件：`<pid> <unix_ms>`。返回 IO 结果，调用方负责重试；失败计数累加，成功清零。
pub fn write_stamp(path: &Path, pid: u32) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::write(path, format!("{} {}\n", pid, crate::ids::now_ms())) {
        Ok(()) => {
            WRITE_FAILS.store(0, Ordering::SeqCst);
            Ok(())
        }
        Err(e) => {
            WRITE_FAILS.fetch_add(1, Ordering::SeqCst);
            Err(e)
        }
    }
}

/// 读心跳文件距今多少毫秒；缺失/损坏返回 None。
pub fn read_stamp_age_ms(path: &Path) -> Option<u64> {
    let s = std::fs::read_to_string(path).ok()?;
    let ts = s.split_whitespace().last()?.parse::<i64>().ok()?;
    let now = crate::ids::now_ms();
    Some(if now >= ts { (now - ts) as u64 } else { 0 })
}

/// 按环境变量启动看门狗线程（各 svc 入口 `main()` 开头调用一次）。
pub fn spawn_guards_from_env() {
    if let Some(p) = std::env::var_os("HC_HEARTBEAT_FILE") {
        beat(); // 给启动阶段 3s 宽限，之后必须由主循环持续 beat()
        spawn_heartbeat(PathBuf::from(p));
    }
    if let Some(p) = std::env::var_os("HC_SUPERVISOR_HB") {
        spawn_supervisor_watch(PathBuf::from(p));
    }
}

/// 起后台线程周期写自己的心跳（覆盖写）；**仅当主循环 `beat()` 有推进时才写**（B2）。
pub fn spawn_heartbeat(path: PathBuf) {
    let pid = std::process::id();
    let _ = thread::Builder::new()
        .name("hc-heartbeat".into())
        .spawn(move || {
            let mut last_seen = 0u64;
            loop {
                let current = MAIN_BEAT_MS.load(Ordering::SeqCst);
                if let Some(seen) = should_write_heartbeat(last_seen, current) {
                    // 写盘失败：保持 last_seen，下一拍自动重试；失败次数由 write_stamp 累计，不再静默吞错。
                    if write_stamp(&path, pid).is_ok() {
                        last_seen = seen;
                    }
                }
                thread::sleep(Duration::from_millis(HB_INTERVAL_MS));
            }
        });
}

/// 起后台线程盯 supervisor 心跳；超过 1.5s 没更新即 `exit(0)`（D10 孤儿自清）。
pub fn spawn_supervisor_watch(path: PathBuf) {
    let _ = thread::Builder::new()
        .name("hc-sup-watch".into())
        .spawn(move || {
            let started = Instant::now();
            loop {
                thread::sleep(Duration::from_millis(HB_INTERVAL_MS));
                let age = read_stamp_age_ms(&path);
                let stale = match age {
                    Some(a) => a > SUPERVISOR_STALE_MS,
                    None => started.elapsed() > Duration::from_millis(SUPERVISOR_STALE_MS),
                };
                if stale
                    && started.elapsed()
                        > Duration::from_millis(SUPERVISOR_STALE_MS + HB_INTERVAL_MS)
                {
                    std::process::exit(0);
                }
            }
        });
}

/// 控制台主窗正常关闭时调用：若在 supervisor 下运行，写退出请求文件触发整体清理（D9）。
pub fn request_supervisor_quit() {
    let Some(p) = std::env::var_os("HC_QUIT_REQUEST") else {
        return;
    };
    let path = PathBuf::from(p);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, format!("{}\n", std::process::id()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_roundtrip_and_age() {
        let dir = std::env::temp_dir().join(format!("hc-base-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = hb_file_for(&dir, "display");
        assert!(read_stamp_age_ms(&p).is_none());
        write_stamp(&p, 1234).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("1234 "), "{text}");
        let age = read_stamp_age_ms(&p).unwrap();
        assert!(age < 1000, "age={age}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn heartbeat_only_writes_when_main_loop_beats() {
        // 首拍（last_seen=0）写一次；主循环时间戳不变 → 不再写（让文件变旧被 supervisor 判卡死）；
        // 主循环再 beat() 出新时间戳 → 重新写。
        assert_eq!(should_write_heartbeat(0, 1000), Some(1000));
        assert_eq!(should_write_heartbeat(1000, 1000), None);
        assert_eq!(should_write_heartbeat(1000, 0), None);
        assert_eq!(should_write_heartbeat(1000, 1300), Some(1300));
    }
}
