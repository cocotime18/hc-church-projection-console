//! 第一批整改真机演练（默认 `#[ignore]`；手动：
//! `cargo test -p hc-supervisor --test first_batch_drills -- --ignored --nocapture --test-threads=1`）。
//!
//! - B1：杀掉真实 core 进程 → supervisor 重启 core 换新端口 → console-ui / display / media / service
//!   四个真实客户端全部重新连上新端口（netstat 核对各客户端 pid 到新 core 端口的 ESTABLISHED 连接）；
//! - B2：display 主循环卡死（心跳线程仍存活）→ 心跳停止刷新 → supervisor 3s 超时强杀重启（旧 D7 的 NtSuspend
//!   会连心跳线程一起挂起，测不到「主循环卡死」；这里用 debug 演练钩子只卡主循环）。

mod common;

use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for ent in std::fs::read_dir(src).unwrap() {
        let ent = ent.unwrap();
        let p = ent.path();
        let to = dst.join(ent.file_name());
        if p.is_dir() {
            copy_dir(&p, &to);
        } else {
            std::fs::copy(&p, &to).unwrap();
        }
    }
}

fn runtime_path() -> PathBuf {
    hc_base::runtime::runtime_json_path()
}

fn read_runtime() -> Option<Value> {
    std::fs::read(runtime_path())
        .ok()
        .and_then(|r| serde_json::from_slice(&r).ok())
}

fn wait_runtime_upto(what: &str, pred: impl Fn(&Value) -> bool, secs: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = read_runtime() {
            if pred(&v) {
                return v;
            }
        }
        if Instant::now() >= deadline {
            panic!(
                "等 runtime.json 条件超时（{what}），当前: {:?}",
                read_runtime()
            );
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let p = l.local_addr().unwrap().port();
    drop(l);
    p
}

struct Stack {
    sup: Child,
    tmp: PathBuf,
    log: PathBuf,
}

fn spawn_supervisor(
    exe: &Path,
    tmp: &Path,
    token: &str,
    port: u16,
    extra_env: &[(&str, String)],
) -> std::io::Result<Child> {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(exe);
    cmd.current_dir(tmp)
        .env("HC_LAN_PORT", port.to_string())
        .env_remove("HC_EXTERNAL_PORT")
        .env("HC_API_PORT", "0")
        .env("HC_GUEST_PORT", "0");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.args(["--token", token, "--root", &tmp.to_string_lossy()])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

fn start_stack(tag: &str, extra_env: &[(&str, String)]) -> Option<Stack> {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let dir = exe.parent().unwrap().to_path_buf();
    for need in [
        "hc-core-svc.exe",
        "hc-console-ui-svc.exe",
        "hc-display-svc.exe",
        "hc-media-svc.exe",
        "hc-service-svc.exe",
    ] {
        if !dir.join(need).exists() {
            eprintln!("skip: 同目录未找到 {need}（先 cargo build --workspace）");
            return None;
        }
    }
    let _ = std::fs::remove_file(runtime_path());
    let tmp = std::env::temp_dir().join(format!("hc-first-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    copy_dir(
        &repo_root().join("tests/fixtures/old-data"),
        &tmp.join("data"),
    );
    std::fs::write(
        tmp.join("hc.paths.json"),
        r#"{"dataRoot":"./data","fontsRoot":"./content","assetsRoot":"./assets","legacyMediaRoot":"D:/date","uiWebRoot":"./ui-web"}"#,
    )
    .unwrap();
    let token = format!("first-{tag}-token");
    let sup = spawn_supervisor(&exe, &tmp, &token, free_port(), extra_env).unwrap();
    wait_runtime_upto(
        "首启全部子进程",
        |v| {
            v["core_addr"]
                .as_str()
                .map(|s| !s.is_empty())
                .unwrap_or(false)
                && ["core", "console-ui", "display", "media", "service"]
                    .iter()
                    .all(|k| v["children"][k].as_u64().unwrap_or(0) > 0)
        },
        20,
    );
    std::thread::sleep(Duration::from_millis(900));
    let log = tmp.join("logs").join("supervisor.log");
    Some(Stack { sup, tmp, log })
}

fn finish(stack: &mut Stack, guard: &mut common::KillGuard) {
    let _ = stack.sup.kill();
    let _ = stack.sup.wait();
    if let Some(rt) = read_runtime() {
        if let Some(ch) = rt["children"].as_object() {
            for (_, pid) in ch {
                if let Some(pid) = pid.as_u64() {
                    common::taskkill(pid as u32);
                }
            }
        }
    }
    let _ = std::fs::remove_file(runtime_path());
    let _ = std::fs::remove_dir_all(&stack.tmp);
    guard.disarm();
}

fn read_log(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// 查当前所有 ESTABLISHED 到 `127.0.0.1:<core_port>` 的客户端 pid 集合（netstat -ano -p tcp）。
fn established_pids(core_port: u16) -> HashSet<u32> {
    let Ok(out) = Command::new("netstat")
        .args(["-ano", "-p", "tcp"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return HashSet::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let remote = format!("127.0.0.1:{core_port}");
    let mut set = HashSet::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 5 && cols[0] == "TCP" && cols[2] == remote && cols[3] == "ESTABLISHED" {
            if let Ok(pid) = cols[4].parse::<u32>() {
                set.insert(pid);
            }
        }
    }
    set
}

#[test]
#[ignore = "第一批 B1 真机演练：杀 core 后 4 个真实客户端重连新端口"]
fn b1_kill_core_all_real_clients_reconnect_new_port() {
    let _lock = common::acquire_lock();
    let Some(mut stack) = start_stack("b1", &[]) else {
        return;
    };
    let mut guard = common::KillGuard::new(stack.sup.id());
    let rt0 = read_runtime().unwrap();
    let core0 = rt0["children"]["core"].as_u64().unwrap();
    let addr0 = rt0["core_addr"].as_str().unwrap().to_string();
    let clients: Vec<(&str, u32)> = ["console-ui", "display", "media", "service"]
        .iter()
        .map(|k| (*k, rt0["children"][*k].as_u64().unwrap() as u32))
        .collect();
    // 确认首连都已建立（每个客户端至少有一条到旧 core 端口的 ESTABLISHED 连接）
    let old_port: u16 = addr0.rsplit(':').next().unwrap().parse().unwrap();
    let t0 = Instant::now();
    let old_conns = loop {
        let s = established_pids(old_port);
        if clients.iter().all(|(_, p)| s.contains(p)) {
            break s;
        }
        if t0.elapsed() > Duration::from_secs(8) {
            panic!("首连未全部建立：port={old_port} conns={s:?} clients={clients:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(clients.iter().all(|(_, p)| old_conns.contains(p)));

    // 强杀真实 core 进程
    common::taskkill(core0 as u32);
    let t = Instant::now();
    let rt1 = wait_runtime_upto(
        "core 重启换新端口",
        |v| {
            v["children"]["core"]
                .as_u64()
                .map(|p| p != 0 && p != core0)
                .unwrap_or(false)
                && v["core_addr"].as_str() != Some(addr0.as_str())
        },
        10,
    );
    let addr1 = rt1["core_addr"].as_str().unwrap().to_string();
    let core1 = rt1["children"]["core"].as_u64().unwrap();
    let new_port: u16 = addr1.rsplit(':').next().unwrap().parse().unwrap();
    assert_ne!(new_port, old_port, "新 core 端口应不同");

    // 等 4 个真实客户端进程都连上新端口（pid 不变；不允许靠 supervisor 重启客户端来蒙混）
    let deadline = Instant::now() + Duration::from_secs(10);
    let last = loop {
        let s = established_pids(new_port);
        if clients.iter().all(|(_, p)| s.contains(p)) {
            break s;
        }
        if Instant::now() >= deadline {
            panic!(
                "10s 内仍有客户端未重连新 core {addr1}：已连 pid={s:?}，期望 pid={:?}",
                clients
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let ms = t.elapsed().as_millis();
    eprintln!("B1 杀 core({core0}) → 新 core({core1}) {addr1}，4 真实客户端重连完成 {ms} ms");
    for (role, pid) in &clients {
        assert_eq!(
            rt1["children"][*role].as_u64(),
            Some(*pid as u64),
            "{role} 不应被重启，应靠自身重连"
        );
        assert!(
            last.contains(pid),
            "{role} pid={pid} 未连上新 core（conns={last:?}）"
        );
    }
    assert!(ms <= 8000, "core 崩溃到 4 客户端重连应 ≤8s，实际 {ms} ms");
    let log = read_log(&stack.log);
    assert!(
        log.contains("core-svc 重启成功 READY"),
        "日志缺 core 重启:\n{log}"
    );
    finish(&mut stack, &mut guard);
}

#[test]
#[ignore = "第一批 B2 真机演练：主循环卡死但心跳线程存活也能被 3s 超时强杀重启"]
fn b2_main_loop_stall_detected_even_with_live_hb_thread() {
    let _lock = common::acquire_lock();
    let marker =
        std::env::temp_dir().join(format!("hc-first-b2-stall-{}.flag", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let env = vec![
        ("HC_TEST_STALL_ROLE", "display".to_string()),
        ("HC_TEST_STALL_MS", "8000".to_string()),
        ("HC_TEST_STALL_FILE", marker.to_string_lossy().to_string()),
    ];
    let Some(mut stack) = start_stack("b2", &env) else {
        return;
    };
    let mut guard = common::KillGuard::new(stack.sup.id());
    let rt0 = read_runtime().unwrap();
    let disp0 = rt0["children"]["display"].as_u64().unwrap();
    let core0 = rt0["children"]["core"].as_u64().unwrap();
    let t = Instant::now();
    let rt1 = wait_runtime_upto(
        "display 主循环卡死 → 心跳停写 → 3s 超时强杀重启",
        |v| {
            v["children"]["display"]
                .as_u64()
                .map(|p| p != 0 && p != disp0)
                .unwrap_or(false)
                && v["restarts"]["display"].as_u64().unwrap_or(0) >= 1
        },
        12,
    );
    let ms = t.elapsed().as_millis();
    eprintln!("B2 display 主循环卡死（心跳线程未挂起）→ 强杀重启 {ms} ms");
    assert!(ms <= 8000, "应在约 3s 心跳超时后强杀重启，实际 {ms} ms");
    assert_eq!(
        rt1["children"]["core"].as_u64(),
        Some(core0),
        "core 不应受影响"
    );
    let disp1 = rt1["children"]["display"].as_u64().unwrap();
    assert_ne!(disp1, disp0);
    let log = read_log(&stack.log);
    assert!(log.contains("display 心跳超时"), "日志缺超时记录:\n{log}");
    assert!(log.contains("判定卡死，强制结束"), "日志缺强杀记录:\n{log}");
    // 重启后的 display 不应陷入循环重启（marker 文件只让第一次卡死）
    std::thread::sleep(Duration::from_millis(1600));
    let rt2 = read_runtime().unwrap();
    assert_eq!(
        rt2["children"]["display"].as_u64(),
        Some(disp1),
        "重启后的 display 不应再次卡死: {log}"
    );
    let _ = std::fs::remove_file(&marker);
    finish(&mut stack, &mut guard);
}

#[test]
#[ignore = "第一批 B8 真机演练：supervisor 主循环 panic 被 catch_unwind 捕获并落日志"]
fn b8_supervisor_panic_is_caught_and_logged() {
    let _lock = common::acquire_lock();
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let tmp = std::env::temp_dir().join(format!("hc-first-b8-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let out = Command::new(&exe)
        .current_dir(&tmp)
        .env("HC_SUPERVISOR_TEST_PANIC", "1")
        .env("HC_LAN_PORT", free_port().to_string())
        .env("HC_API_PORT", "0")
        .env("HC_GUEST_PORT", "0")
        .args([
            "--token",
            "first-b8-token",
            "--root",
            &tmp.to_string_lossy(),
        ])
        .output()
        .expect("运行注入 panic 的 supervisor");
    let code = out.status.code();
    let log = read_log(&tmp.join("logs").join("supervisor.log"));
    eprintln!("B8 supervisor 注入 panic → exit={code:?}");
    assert_eq!(
        code,
        Some(1),
        "捕获 panic 后应 exit(1) 而非 abort；log:\n{log}"
    );
    assert!(
        log.contains("supervisor 主循环 panic，已捕获: 演练注入的 supervisor panic"),
        "日志缺 panic 捕获记录:\n{log}"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}
