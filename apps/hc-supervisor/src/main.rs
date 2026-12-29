//! `hc-supervisor`（发布名 `HC投影控制台.exe`）：单实例、拉起子进程、心跳看门狗、退避重启、退出清理
//! 规格：docs/01-施工图.md P4-3、docs/03 §5、docs/06-进程与系统规格.md §1。
//!
//! 顺序：单实例互斥 → 起 `hc-core-svc --token` 等 stdout `READY <port>` → 写会话目录 `runtime.json`（路径解析见 `hc_base::session`）
//! → 并行起 console-ui / display / media / service（`--core addr --token hex --supervisor-pid pid`）
//! → 监督循环：子进程退出或 core 心跳 3 次超时 → 记 `logs/supervisor.log` → 退避 0.3/1/2/5/10 s 重启（无限）
//! → 退出时先停客户端子进程再停 core，删除 runtime.json。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // 发布版为 GUI 子系统：双击不弹黑色控制台窗口
#![allow(unsafe_code)] // 仅 CreateMutexW 单实例互斥一处

use hc_base::paths::Paths;
use hc_ipc::IpcClient;
use serde_json::json;
use std::io::{BufRead, BufReader, Write as _};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// 子进程（core / UI / display / media / service）均为 console 子系统；
/// 由 GUI 子系统的 supervisor 启动时必须带 CREATE_NO_WINDOW，避免弹出黑色控制台窗口。
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

fn arg_value(flag: &str) -> Option<String> {
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == flag {
            return it.next();
        }
    }
    None
}

fn gen_token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:032x}{:08x}", std::process::id())
}

/// 退避序列：第 1 次重启等 0.3s，其后 1 / 2 / 5 / 10s（之后一直 10s）。
pub fn backoff(attempt: u32) -> Duration {
    let ms = match attempt {
        0 | 1 => 300,
        2 => 1000,
        3 => 2000,
        4 => 5000,
        _ => 10000,
    };
    Duration::from_millis(ms)
}

/// 单实例：命名互斥体 `Local\HCConsoleSupervisor_v11`（已有实例返回 false）。
/// 2026-12-27：`HC_SUPERVISOR_MUTEX` 可覆盖互斥体名（只给故障演练/门禁测试避让正在运行的生产栈用；默认名不变）。
pub fn single_instance() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    let name = std::env::var("HC_SUPERVISOR_MUTEX")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Local\\HCConsoleSupervisor_v11".to_string());
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: 宽字符串本地存活；句柄有意不关闭，进程存活期间持有锁。
    unsafe {
        match CreateMutexW(None, false, PCWSTR::from_raw(wide.as_ptr())) {
            Ok(handle) if !handle.is_invalid() => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(handle);
                    return false;
                }
                // 不调用 CloseHandle：句柄随进程存活一直持有，进程退出即释放
                true
            }
            _ => true,
        }
    }
}

fn log_line(path: &Path, msg: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "[{}] {}", hc_base::time::now_local(), msg);
    }
}

fn runtime_path() -> PathBuf {
    hc_base::session::runtime_json_path()
}

fn session_dir() -> PathBuf {
    hc_base::watch::session_dir()
}

fn quit_request_path() -> PathBuf {
    session_dir().join("quit.request")
}

fn supervisor_hb_path() -> PathBuf {
    session_dir().join("hb-supervisor.txt")
}

/// 查进程可执行文件全路径（只用于启动时确认残留 pid 确实是我们 exe_dir 下的 hc-*.exe，防 pid 复用误杀）。
fn process_exe_path(pid: u32) -> Option<PathBuf> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    // SAFETY: OpenProcess 只查询权限；失败返回 None。缓冲在栈上、CloseHandle 成对释放。
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(h);
        ok.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(
            &buf[..len as usize],
        )))
    }
}

/// 启动时清理上次（被强杀的）supervisor 留下的同目录 hc-*.exe 孤儿进程（D10）。
fn cleanup_stale_children(exe_dir: &Path, log_path: &Path) {
    let path = runtime_path();
    let Ok(raw) = std::fs::read(&path) else {
        return;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    if let Some(map) = v["children"].as_object() {
        for (role, pidv) in map {
            let Some(pid) = pidv.as_u64() else {
                continue;
            };
            let Some(exe) = process_exe_path(pid as u32) else {
                continue;
            };
            let same_dir = exe
                .parent()
                .map(|d| {
                    d.to_string_lossy()
                        .eq_ignore_ascii_case(&exe_dir.to_string_lossy())
                })
                .unwrap_or(false);
            let name = exe
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if same_dir && name.starts_with("hc-") && name.ends_with(".exe") {
                let _ = std::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/F"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                log_line(
                    log_path,
                    &format!("清理上次残留 {role} pid={pid}（{}）", exe.display()),
                );
            }
        }
    }
    let _ = std::fs::remove_file(&path);
}

fn write_runtime(core_addr: Option<&str>, token: &str, children: &[(&str, Option<u32>, u32)]) {
    let path = runtime_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut map = serde_json::Map::new();
    let mut rmap = serde_json::Map::new();
    for (role, pid, restarts) in children {
        if let Some(pid) = pid {
            map.insert((*role).to_string(), json!(pid));
        }
        rmap.insert((*role).to_string(), json!(restarts));
    }
    let v = json!({
        "v": 1,
        "core_addr": core_addr.unwrap_or(""),
        "token": token,
        "supervisor_pid": std::process::id(),
        "children": map,
        "restarts": rmap,
        "updated_ms": hc_base::ids::now_ms(),
    });
    let _ = std::fs::write(&path, serde_json::to_vec_pretty(&v).unwrap_or_default());
}

/// 起 core-svc 并等 stdout 的 `READY <port>`（10s 超时；超时/提前退出返回 Err）。
fn start_core(
    exe: &Path,
    token: &str,
    root: Option<&Path>,
    restarted: bool,
) -> Result<(Child, String), String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--token").arg(token);
    if let Some(r) = root {
        cmd.arg("--root").arg(r);
    }
    if restarted {
        cmd.arg("--restarted");
    }
    cmd.env("HC_SUPERVISOR_HB", supervisor_hb_path());
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("spawn core: {e}"))?;
    let stdout = child.stdout.take().ok_or("core stdout 不可用")?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut line = String::new();
        while r.read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
            let _ = tx.send(line.trim().to_string());
            line.clear();
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let sup_pid = std::process::id();
    let mut last_hb = Instant::now();
    loop {
        // 2026-12-27：等 READY 的这段阻塞时间也要给 supervisor 心跳续命（主循环此刻还轮不到写）。
        // 否则首启/重启 core 超过 ~1.5s（冷启动、磁盘忙、杀软扫描）时，core 的 supervisor-watch 会
        // 把正在等它的 supervisor 判死 → 新 core 自己 exit(0) → 报「core 在 READY 前退出」并连环重试失败。
        if last_hb.elapsed() >= Duration::from_millis(300) {
            last_hb = Instant::now();
            let _ = hc_base::watch::write_stamp(&supervisor_hb_path(), sup_pid);
        }
        let remain = deadline.saturating_duration_since(Instant::now());
        if remain.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("等 core READY 超时".into());
        }
        match rx.recv_timeout(remain.min(Duration::from_millis(250))) {
            Ok(line) => {
                if let Some(p) = line.strip_prefix("READY ") {
                    if let Ok(port) = p.trim().parse::<u16>() {
                        return Ok((child, format!("127.0.0.1:{port}")));
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("core 在 READY 前退出".into());
            }
        }
    }
}

fn spawn_client(
    exe: &Path,
    core_addr: &str,
    token: &str,
    sup_pid: u32,
    role: &str,
) -> std::io::Result<Child> {
    let mut cmd = Command::new(exe);
    cmd.args([
        "--core",
        core_addr,
        "--token",
        token,
        "--supervisor-pid",
        &sup_pid.to_string(),
    ])
    .env(
        "HC_HEARTBEAT_FILE",
        hc_base::watch::hb_file_for(&session_dir(), role),
    )
    .env("HC_SUPERVISOR_HB", supervisor_hb_path());
    if role == "console-ui" {
        cmd.env("HC_QUIT_REQUEST", quit_request_path());
    }
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// 心跳连续未更新多少次才判定卡死并强杀（容错：单次 miss 可能是写盘/IO 瞬时失败，不误杀仍在运行的进程）。
const STALE_KILL_HITS: u32 = 2;

struct ClientProc {
    role: &'static str,
    exe: PathBuf,
    child: Option<Child>,
    restarts: u32,
    next_at: Instant,
    spawned_at: Instant,
    /// 连续心跳未更新计数；心跳恢复或重启后清零。
    stale_hits: u32,
}

struct CoreProc {
    child: Child,
    addr: String,
    restarts: u32,
    fails: u32,
}

fn ping_core(rt: &tokio::runtime::Runtime, addr: &str, token: &str) -> bool {
    rt.block_on(async {
        let r = tokio::time::timeout(Duration::from_millis(1500), async {
            let c = IpcClient::connect(addr, token, "supervisor").await?;
            let _ = c.call("state", json!({})).await?;
            Ok::<(), hc_ipc::IpcError>(())
        })
        .await;
        matches!(r, Ok(Ok(())))
    })
}

fn pid_of(c: &Option<Child>) -> Option<u32> {
    c.as_ref().map(|c| c.id())
}

fn kill_child(c: &mut Option<Child>) {
    if let Some(mut ch) = c.take() {
        let _ = ch.kill();
        let _ = ch.wait();
    }
}

fn main() {
    // B8：supervisor 是最后一道兜底，主循环 panic 必须捕获并写日志（不能 abort 静默死）
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run_supervisor));
    if let Err(payload) = result {
        let msg = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "未知 panic".to_string());
        let root = arg_value("--root")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let log_path = match Paths::load(&root) {
            Ok(p) => p.logs_file("supervisor"),
            Err(_) => root.join("logs").join("supervisor.log"),
        };
        log_line(
            &log_path,
            &format!("supervisor 主循环 panic，已捕获: {msg}"),
        );
        std::process::exit(1);
    }
}

fn run_supervisor() {
    if std::env::args().any(|a| a == "--version") {
        // GUI 子系统下可能没有 stdout；忽略写入失败，避免 --version 时 panic
        let _ = writeln!(
            std::io::stdout(),
            "{} {}",
            hc_base::config::APP_NAME,
            hc_base::config::APP_VERSION
        );
        return;
    }
    if !single_instance() {
        let _ = writeln!(std::io::stderr(), "hc-supervisor: 已有实例在运行，退出");
        std::process::exit(0);
    }
    let token = arg_value("--token").unwrap_or_else(gen_token);
    let root_arg = arg_value("--root").map(PathBuf::from);
    let root = root_arg.clone().unwrap_or_else(|| {
        // v1.1：无 --root 时从 exe 所在目录向上找 hc.paths.json（便于从快捷方式/虚拟桌面直接拉起）
        std::env::current_exe()
            .ok()
            .and_then(|p| {
                let mut d = p.parent().map(Path::to_path_buf);
                while let Some(dir) = d {
                    if dir.join("hc.paths.json").exists() {
                        return Some(dir);
                    }
                    d = dir.parent().map(Path::to_path_buf);
                }
                None
            })
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    });
    let log_path = match Paths::load(&root) {
        Ok(p) => p.logs_file("supervisor"),
        Err(_) => root.join("logs").join("supervisor.log"),
    };
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let exit_after: Option<Duration> = arg_value("--exit-after-ms")
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis);
    let sup_pid = std::process::id();
    log_line(&log_path, &format!("supervisor 启动 pid={sup_pid}"));
    // B8 演练钩子：仅测试显式注入时触发，验证 catch_unwind 能落日志并退出（不 abort）
    if std::env::var("HC_SUPERVISOR_TEST_PANIC")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        panic!("演练注入的 supervisor panic");
    }
    let _ = std::fs::create_dir_all(session_dir());
    cleanup_stale_children(&exe_dir, &log_path);
    let _ = std::fs::remove_file(quit_request_path());
    let _ = hc_base::watch::write_stamp(&supervisor_hb_path(), sup_pid);

    // Ctrl+C → 置 STOP，由主循环统一清理子进程
    std::thread::spawn(|| {
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            rt.block_on(async {
                let _ = tokio::signal::ctrl_c().await;
                STOP.store(true, Ordering::SeqCst);
            });
        }
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| {
            log_line(&log_path, &format!("tokio runtime 创建失败: {e}"));
            std::process::exit(5);
        });

    // 1) 起 core-svc 并等 READY
    let core_exe = exe_dir.join("hc-core-svc.exe");
    let mut core: Option<CoreProc> = None;
    let mut core_restarts: u32 = 0;
    let mut core_retry_count: u32 = 0;
    let mut ever_started = false;
    match start_core(&core_exe, &token, root_arg.as_deref(), false) {
        Ok((child, addr)) => {
            ever_started = true;
            log_line(
                &log_path,
                &format!("core-svc READY {addr} pid={}", child.id()),
            );
            core = Some(CoreProc {
                child,
                addr,
                restarts: 0,
                fails: 0,
            });
        }
        Err(e) => log_line(&log_path, &format!("core-svc 首次启动失败: {e}")),
    }

    // 2) 并行起 console-ui / display / media / service
    let mut clients: Vec<ClientProc> = [
        ("console-ui", "hc-console-ui-svc.exe"),
        ("display", "hc-display-svc.exe"),
        ("media", "hc-media-svc.exe"),
        ("service", "hc-service-svc.exe"),
    ]
    .iter()
    .map(|(role, exe)| {
        let exe = exe_dir.join(exe);
        let child = core
            .as_ref()
            .and_then(|c| spawn_client(&exe, &c.addr, &token, sup_pid, role).ok());
        if let Some(ch) = &child {
            log_line(&log_path, &format!("启动 {role} pid={}", ch.id()));
        }
        ClientProc {
            role,
            exe,
            child,
            restarts: 0,
            next_at: Instant::now(),
            spawned_at: Instant::now(),
            stale_hits: 0,
        }
    })
    .collect();

    let snapshot_pids = |core: &Option<CoreProc>,
                         clients: &[ClientProc],
                         core_restarts: u32|
     -> Vec<(&'static str, Option<u32>, u32)> {
        let mut v: Vec<(&'static str, Option<u32>, u32)> = vec![(
            "core",
            core.as_ref().map(|c| c.child.id()),
            core.as_ref().map(|c| c.restarts).unwrap_or(core_restarts),
        )];
        for c in clients {
            v.push((c.role, pid_of(&c.child), c.restarts));
        }
        v
    };
    write_runtime(
        core.as_ref().map(|c| c.addr.as_str()),
        &token,
        &snapshot_pids(&core, &clients, core_restarts),
    );
    // 3) 监督循环
    let started = Instant::now();
    let mut last_ping = Instant::now();
    let mut last_pid_dump = Instant::now();
    let mut last_hb = Instant::now();
    let mut exit_code: i32 = 0;
    loop {
        if STOP.load(Ordering::SeqCst) {
            log_line(&log_path, "收到停止信号");
            break;
        }
        if quit_request_path().exists() {
            log_line(&log_path, "收到控制台正常退出请求（关闭主窗）");
            let _ = std::fs::remove_file(quit_request_path());
            break;
        }
        if last_hb.elapsed() >= Duration::from_millis(300) {
            last_hb = Instant::now();
            let _ = hc_base::watch::write_stamp(&supervisor_hb_path(), sup_pid);
        }
        if let Some(d) = exit_after {
            if started.elapsed() >= d {
                log_line(&log_path, "exit-after-ms 到期，退出");
                break;
            }
        }

        // 3.1 core 存活检查
        if let Some(c) = core.as_mut() {
            if let Ok(Some(st)) = c.child.try_wait() {
                log_line(
                    &log_path,
                    &format!("core-svc 退出 code={:?}，准备重启", st.code()),
                );
                core = None;
                core_restarts += 1;
            }
        }
        if core.is_none() {
            // D11：core 启动失败重试 3 次后退出并写日志（不静默卡死）
            if core_retry_count >= 3 {
                log_line(
                    &log_path,
                    &format!(
                        "core-svc 连续失败 3 次（共 {core_retry_count} 次重试），supervisor 退出"
                    ),
                );
                exit_code = 2;
                break;
            }
            // core 挂了：退避后重启，重启期间用退避序列控制频率
            let attempt = core_retry_count + 1;
            let wait = backoff(attempt);
            log_line(
                &log_path,
                &format!("core-svc 将在 {:?} 后重启（第 {attempt} 次重试）", wait),
            );
            let until = Instant::now() + wait;
            loop {
                if STOP.load(Ordering::SeqCst) || Instant::now() >= until {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if STOP.load(Ordering::SeqCst) {
                continue;
            }
            match start_core(&core_exe, &token, root_arg.as_deref(), ever_started) {
                Ok((child, addr)) => {
                    ever_started = true;
                    core_retry_count = 0;
                    log_line(
                        &log_path,
                        &format!("core-svc 重启成功 READY {addr} pid={}", child.id()),
                    );
                    core = Some(CoreProc {
                        child,
                        addr,
                        restarts: core_restarts,
                        fails: 0,
                    });
                    write_runtime(
                        core.as_ref().map(|c| c.addr.as_str()),
                        &token,
                        &snapshot_pids(&core, &clients, core_restarts),
                    );
                }
                Err(e) => {
                    core_retry_count += 1;
                    log_line(
                        &log_path,
                        &format!("core-svc 重启失败（{core_retry_count}/3）: {e}"),
                    );
                }
            }
        }

        // 3.2 客户端子进程退出检查 + 心跳超时看门狗 + 到期重启
        let core_addr = core.as_ref().map(|c| c.addr.clone());
        for c in clients.iter_mut() {
            let role = c.role;
            let mut exited_code: Option<Option<i32>> = None;
            let mut hung_pid: Option<u32> = None;
            if let Some(ch) = c.child.as_mut() {
                match ch.try_wait() {
                    Ok(Some(st)) => exited_code = Some(st.code()),
                    _ => {
                        // D7：启动 1.5s 后心跳文件仍不更新 → 判卡死；两连击容错：单次 miss 可能是写盘/IO 瞬时失败，
                        // 进程仍在时先记录并排查，连续 STALE_KILL_HITS 次未更新才强杀（区分 IO 失败与真卡死）。
                        if c.spawned_at.elapsed()
                            >= Duration::from_millis(hc_base::watch::CLIENT_STALE_MS / 2)
                        {
                            let hb = hc_base::watch::hb_file_for(&session_dir(), role);
                            let stale = match hc_base::watch::read_stamp_age_ms(&hb) {
                                Some(age) => age > hc_base::watch::CLIENT_STALE_MS,
                                None => {
                                    c.spawned_at.elapsed()
                                        > Duration::from_millis(hc_base::watch::CLIENT_STALE_MS)
                                }
                            };
                            if stale {
                                c.stale_hits += 1;
                                if c.stale_hits >= STALE_KILL_HITS {
                                    hung_pid = Some(ch.id());
                                    let _ = ch.kill();
                                    let _ = ch.wait();
                                } else {
                                    log_line(
                                        &log_path,
                                        &format!(
                                            "{} 心跳未更新（第 {}/{} 次）；进程仍在，暂不结束，排查写盘/IO 异常",
                                            role,
                                            c.stale_hits,
                                            STALE_KILL_HITS
                                        ),
                                    );
                                }
                            } else {
                                c.stale_hits = 0;
                            }
                        }
                    }
                }
            }
            if let Some(code) = exited_code {
                log_line(
                    &log_path,
                    &format!(
                        "{} 退出 code={:?}，{:.1}s 后重启",
                        role,
                        code,
                        backoff(c.restarts + 1).as_secs_f32()
                    ),
                );
                c.child = None;
                c.restarts += 1;
                c.stale_hits = 0;
                c.next_at = Instant::now() + backoff(c.restarts);
            } else if let Some(pid) = hung_pid {
                log_line(
                    &log_path,
                    &format!(
                        "{} 心跳超时（>{}s 未更新），连续 {} 次未刷新，判定卡死，强制结束 pid={pid}，{:.1}s 后重启",
                        role,
                        hc_base::watch::CLIENT_STALE_MS / 1000,
                        STALE_KILL_HITS,
                        backoff(c.restarts + 1).as_secs_f32()
                    ),
                );
                c.child = None;
                c.restarts += 1;
                c.stale_hits = 0;
                c.next_at = Instant::now() + backoff(c.restarts);
            }
            if c.child.is_none() && Instant::now() >= c.next_at {
                if let Some(addr) = &core_addr {
                    match spawn_client(&c.exe, addr, &token, sup_pid, role) {
                        Ok(ch) => {
                            log_line(
                                &log_path,
                                &format!("重启 {} pid={}（第 {} 次）", role, ch.id(), c.restarts),
                            );
                            c.child = Some(ch);
                            c.spawned_at = Instant::now();
                            c.stale_hits = 0;
                        }
                        Err(e) => {
                            log_line(&log_path, &format!("重启 {} 失败: {e}", role));
                            c.restarts += 1;
                            c.next_at = Instant::now() + backoff(c.restarts);
                        }
                    }
                }
            }
        }

        // 3.3 每秒心跳：core 连续 3 次超时 → 判卡死并杀掉（下一轮走重启）
        if last_ping.elapsed() >= Duration::from_secs(1) {
            last_ping = Instant::now();
            if let Some(c) = core.as_mut() {
                let addr = c.addr.clone();
                if ping_core(&rt, &addr, &token) {
                    c.fails = 0;
                } else {
                    c.fails += 1;
                    log_line(&log_path, &format!("core 心跳失败 {}/3", c.fails.min(3)));
                    if c.fails >= 3 {
                        log_line(&log_path, "core 连续 3 次心跳超时，判定卡死，强制结束");
                        let _ = c.child.kill();
                        let _ = c.child.wait();
                    }
                }
            }
        }

        // 3.4 runtime.json 里的子进程 pid 有变化就重写
        if last_pid_dump.elapsed() >= Duration::from_secs(1) {
            last_pid_dump = Instant::now();
            write_runtime(
                core.as_ref().map(|c| c.addr.as_str()),
                &token,
                &snapshot_pids(&core, &clients, core_restarts),
            );
        }

        std::thread::sleep(Duration::from_millis(100));
    }

    // 4) 退出清理：先停客户端，再停 core
    for c in clients.iter_mut() {
        kill_child(&mut c.child);
    }
    if let Some(mut c) = core.take() {
        let _ = c.child.kill();
        let _ = c.child.wait();
    }
    let _ = std::fs::remove_file(runtime_path());
    for role in ["console-ui", "display", "media", "service"] {
        let _ = std::fs::remove_file(hc_base::watch::hb_file_for(&session_dir(), role));
    }
    let _ = std::fs::remove_file(supervisor_hb_path());
    let _ = std::fs::remove_file(quit_request_path());
    log_line(&log_path, "supervisor 退出，子进程已清理");
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_sequence_matches_spec() {
        assert_eq!(backoff(1), Duration::from_millis(300));
        assert_eq!(backoff(2), Duration::from_millis(1000));
        assert_eq!(backoff(3), Duration::from_millis(2000));
        assert_eq!(backoff(4), Duration::from_millis(5000));
        assert_eq!(backoff(5), Duration::from_millis(10000));
        assert_eq!(backoff(9), Duration::from_millis(10000));
    }
}
