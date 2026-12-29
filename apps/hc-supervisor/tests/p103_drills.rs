//! P10-3 故障演练 D6–D11（真机，默认 `#[ignore]`；手动：
//! `cargo test -p hc-supervisor --test p103_drills -- --ignored --nocapture --test-threads=1`）。
//!
//! - D6  杀 OCR 一次性进程 → 只失败这一单，core/控制台栈不受影响；
//! - D7  display 被挂起（NtSuspendProcess）→ 心跳 3s 超时被强杀并重启；
//! - D8  连续杀同一子进程 6 次 → 退避 0.3/1/2/5/10s 生效、日志有记录；
//! - D9  正常关闭控制台主窗 → supervisor 清理全部子进程、删 runtime.json、无残留；
//! - D10 强杀 supervisor → 子进程看门狗自退；下次启动清理 runtime 残留孤儿；
//! - D11 core 启动失败 → 重试 3 次后退出码 2 并写日志（不静默卡死）。

mod common;

use hc_ipc::IpcClient;
use serde_json::Value;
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

fn wait_runtime(what: &str, pred: impl Fn(&Value) -> bool) -> Value {
    wait_runtime_upto(what, pred, 20)
}

fn taskkill(pid: u64) {
    common::taskkill(pid as u32);
}

fn taskkill_tree(pid: u64) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn hidden_powershell(script: &str) -> bool {
    use std::os::windows::process::CommandExt;
    let st = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    st.map(|s| s.success()).unwrap_or(false)
}

fn alive_pids(pids: &[u32]) -> Vec<u32> {
    let Ok(o) = Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&o.stdout);
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.split(',');
        let _name = parts.next();
        let Some(pid) = parts.next().map(|x| x.trim().trim_matches('"')) else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        if pids.contains(&pid) {
            out.push(pid);
        }
    }
    out
}

fn wait_pids_dead(what: &str, pids: &[u32], secs: u64) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let alive = alive_pids(pids);
        if alive.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            panic!("等进程退出超时（{what}），还活着: {alive:?}（期望退出 {pids:?}）");
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn child_pids(v: &Value) -> Vec<u32> {
    let mut out = Vec::new();
    if let Some(map) = v["children"].as_object() {
        for (_, pid) in map {
            if let Some(pid) = pid.as_u64() {
                if pid > 0 {
                    out.push(pid as u32);
                }
            }
        }
    }
    out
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
    token: String,
}

fn spawn_supervisor(exe: &Path, tmp: &Path, token: &str, port: u16) -> std::io::Result<Child> {
    use std::os::windows::process::CommandExt;
    Command::new(exe)
        .current_dir(tmp)
        .env("HC_LAN_PORT", port.to_string())
        .env_remove("HC_EXTERNAL_PORT")
        .env("HC_API_PORT", "0")
        .env("HC_GUEST_PORT", "0")
        .args(["--token", token, "--root", &tmp.to_string_lossy()])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

fn start_stack(tag: &str) -> Option<Stack> {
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
    let tmp = std::env::temp_dir().join(format!("hc-p103-{tag}-{}", std::process::id()));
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
    let token = format!("p103-{tag}-token");
    let sup = spawn_supervisor(&exe, &tmp, &token, free_port()).unwrap();
    wait_runtime("首启全部子进程", |v| {
        v["core_addr"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
            && ["core", "console-ui", "display", "media", "service"]
                .iter()
                .all(|k| v["children"][k].as_u64().unwrap_or(0) > 0)
    });
    // 等心跳文件都落一次，再开始故障注入
    std::thread::sleep(Duration::from_millis(900));
    let log = tmp.join("logs").join("supervisor.log");
    Some(Stack {
        sup,
        tmp,
        log,
        token,
    })
}

fn finish(stack: &mut Stack, guard: &mut common::KillGuard) {
    let _ = stack.sup.kill();
    let _ = stack.sup.wait();
    if let Some(rt) = read_runtime() {
        for pid in child_pids(&rt) {
            taskkill(pid as u64);
        }
    }
    let _ = std::fs::remove_file(runtime_path());
    let _ = std::fs::remove_dir_all(&stack.tmp);
    guard.disarm();
}

fn read_log(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[test]
#[ignore = "P10-3 D6 真机演练：需要整栈 + 启动/杀 OCR 进程"]
fn p103_d6_kill_ocr_only_fails_one_request() {
    let _lock = common::acquire_lock();
    let Some(mut stack) = start_stack("d6") else {
        return;
    };
    let mut guard = common::KillGuard::new(stack.sup.id());
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let dir = exe.parent().unwrap().to_path_buf();
    let ocr = dir.join("hc-ocr-cli.exe");
    if !ocr.exists() {
        eprintln!("skip: 未找到 hc-ocr-cli.exe");
        finish(&mut stack, &mut guard);
        return;
    }
    let rt0 = read_runtime().unwrap();
    let core_pid = rt0["children"]["core"].as_u64().unwrap();
    let addr = rt0["core_addr"].as_str().unwrap().to_string();
    let img = repo_root().join("tests/golden/stage/03-text-image-block.png");
    let mut child = Command::new(&ocr)
        .args([
            "--image",
            &img.to_string_lossy(),
            "--root",
            &repo_root().to_string_lossy(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 hc-ocr-cli");
    std::thread::sleep(Duration::from_millis(60));
    taskkill_tree(child.id() as u64);
    let st = child.wait().unwrap();
    eprintln!("D6 杀掉的 OCR 进程退出状态: {st:?}");
    assert!(!st.success() || st.code().is_some());

    // 主程序栈不受影响：core 仍能应答 state，pid 不变
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let c = IpcClient::connect(&addr, &stack.token, "d6").await.unwrap();
        let r = c.call("state", serde_json::json!({})).await.unwrap();
        assert!(
            r["itemCount"].as_u64().unwrap_or(0) > 0,
            "杀 OCR 后 core 应正常: {r}"
        );
    });
    let rt1 = read_runtime().unwrap();
    assert_eq!(rt1["children"]["core"].as_u64(), Some(core_pid));
    assert!(rt1["children"]["console-ui"].as_u64().unwrap_or(0) > 0);
    finish(&mut stack, &mut guard);
}

#[test]
#[ignore = "P10-3 D7 真机演练：挂起 display 进程约 4 秒会被 supervisor 强杀重启"]
fn p103_d7_hung_display_is_killed_and_restarted() {
    let _lock = common::acquire_lock();
    let Some(mut stack) = start_stack("d7") else {
        return;
    };
    let mut guard = common::KillGuard::new(stack.sup.id());
    let rt0 = read_runtime().unwrap();
    let disp0 = rt0["children"]["display"].as_u64().unwrap();
    let core0 = rt0["children"]["core"].as_u64().unwrap();
    let ui0 = rt0["children"]["console-ui"].as_u64().unwrap();
    let script = format!(
        r#"Add-Type -Namespace P103 -Name Native -MemberDefinition '[DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h); [DllImport("kernel32.dll")] public static extern IntPtr OpenProcess(uint a, bool b, int p);'; $h=[P103.Native]::OpenProcess(0x0800,$false,{disp0}); [P103.Native]::NtSuspendProcess($h) | Out-Null"#
    );
    assert!(
        hidden_powershell(&script),
        "NtSuspendProcess 挂起 display({disp0}) 失败"
    );
    let t = Instant::now();
    let rt1 = wait_runtime_upto(
        "display 挂起后心跳超时强杀重启",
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
    eprintln!("D7 display 挂起 → 心跳超时强杀并重启 {ms} ms");
    assert!(
        ms <= 9000,
        "应在 3s 心跳超时后立即强杀重启（总耗时 {ms} ms）"
    );
    assert_eq!(
        rt1["children"]["core"].as_u64(),
        Some(core0),
        "core 不应受影响"
    );
    assert_eq!(
        rt1["children"]["console-ui"].as_u64(),
        Some(ui0),
        "UI 不应受影响"
    );
    let disp1 = rt1["children"]["display"].as_u64().unwrap();
    assert_ne!(disp1, disp0);
    let log = read_log(&stack.log);
    assert!(
        log.contains("display 心跳超时"),
        "日志缺 display 超时记录:\n{log}"
    );
    assert!(log.contains("判定卡死，强制结束"), "日志缺强杀记录:\n{log}");
    wait_pids_dead("旧 display 应被杀", &[disp0 as u32], 3);
    finish(&mut stack, &mut guard);
}

#[test]
#[ignore = "P10-3 D8 真机演练：连续杀 media 6 次，完整退避约 30 秒"]
fn p103_d8_backoff_sequence_after_six_kills() {
    let _lock = common::acquire_lock();
    let Some(mut stack) = start_stack("d8") else {
        return;
    };
    let mut guard = common::KillGuard::new(stack.sup.id());
    let rt0 = read_runtime().unwrap();
    let mut prev = rt0["children"]["media"].as_u64().unwrap();
    let expects_ms: [u128; 6] = [300, 1000, 2000, 5000, 10000, 10000];
    let mut observed = Vec::new();
    for (i, expect) in expects_ms.iter().enumerate() {
        let n = (i + 1) as u64;
        let t = Instant::now();
        taskkill(prev);
        let rt = wait_runtime_upto(
            &format!("media 第 {n} 次重启"),
            |v| {
                v["children"]["media"]
                    .as_u64()
                    .map(|p| p != 0 && p != prev)
                    .unwrap_or(false)
                    && v["restarts"]["media"].as_u64().unwrap_or(0) >= n
            },
            16,
        );
        let ms = t.elapsed().as_millis();
        observed.push(ms);
        eprintln!("D8 第 {n} 次杀 media：重启间隔 {ms} ms（期望退避 {expect} ms）");
        assert!(
            ms + 150 >= *expect,
            "第 {n} 次退避不足：{ms} ms < {expect} ms"
        );
        assert!(
            ms <= *expect + 2200,
            "第 {n} 次退避异常偏长：{ms} ms（期望约 {expect} ms）"
        );
        prev = rt["children"]["media"].as_u64().unwrap();
    }
    assert_eq!(observed.len(), 6);
    let log = read_log(&stack.log);
    assert!(
        log.contains("10.0s 后重启"),
        "日志应有 10s 退避记录:\n{log}"
    );
    finish(&mut stack, &mut guard);
}

fn close_main_window(pid: u64) -> bool {
    let script = format!(
        "$p=Get-Process -Id {pid} -ErrorAction SilentlyContinue; if($p){{[bool]$p.CloseMainWindow()}}else{{$false}}"
    );
    hidden_powershell(&script)
}

#[test]
#[ignore = "P10-3 D9 真机演练：正常关闭主窗会结束整栈并删 runtime.json"]
fn p103_d9_normal_window_close_cleans_all() {
    let _lock = common::acquire_lock();
    let Some(mut stack) = start_stack("d9") else {
        return;
    };
    let mut guard = common::KillGuard::new(stack.sup.id());
    let rt0 = read_runtime().unwrap();
    let pids = child_pids(&rt0);
    let ui_pid = rt0["children"]["console-ui"].as_u64().unwrap();
    // 等主窗句柄就绪
    let mut ok = false;
    for _ in 0..15 {
        if close_main_window(ui_pid) {
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(ok, "CloseMainWindow 失败（pid={ui_pid}）");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut status = None;
    loop {
        if let Ok(Some(st)) = stack.sup.try_wait() {
            status = Some(st);
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let status = status.expect("正常关闭主窗后 supervisor 应在 10s 内退出");
    eprintln!("D9 supervisor 正常退出: {status:?}");
    assert!(!runtime_path().exists(), "正常退出应删除 runtime.json");
    wait_pids_dead("正常关闭后全部子进程应退出", &pids, 4);
    let log = read_log(&stack.log);
    assert!(
        log.contains("收到控制台正常退出请求"),
        "日志缺正常退出请求:\n{log}"
    );
    assert!(log.contains("supervisor 退出，子进程已清理"), "{log}");
    finish(&mut stack, &mut guard);
}

#[test]
#[ignore = "P10-3 D10a 真机演练：强杀 supervisor 后子进程因看门狗自行退出"]
fn p103_d10_children_exit_when_supervisor_killed() {
    let _lock = common::acquire_lock();
    let Some(mut stack) = start_stack("d10a") else {
        return;
    };
    let mut guard = common::KillGuard::new(stack.sup.id());
    let rt0 = read_runtime().unwrap();
    let pids = child_pids(&rt0);
    let sup_pid = stack.sup.id();
    taskkill(sup_pid as u64);
    let _ = stack.sup.wait();
    let t = Instant::now();
    wait_pids_dead("supervisor 被强杀后子进程自退", &pids, 6);
    eprintln!(
        "D10a 杀 supervisor({sup_pid}) 后 {} 个子进程全部自退，用时 {} ms",
        pids.len(),
        t.elapsed().as_millis()
    );
    let _ = std::fs::remove_file(runtime_path());
    let _ = std::fs::remove_dir_all(&stack.tmp);
    guard.disarm();
}

#[test]
#[ignore = "P10-3 D10b 真机演练：下次启动清理上次 runtime.json 留下的同目录孤儿"]
fn p103_d10_next_start_cleans_stale_orphan() {
    use std::os::windows::process::CommandExt;
    let _lock = common::acquire_lock();
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let dir = exe.parent().unwrap().to_path_buf();
    let svc = dir.join("hc-service-svc.exe");
    if !svc.exists() {
        eprintln!("skip: 未找到 hc-service-svc.exe");
        return;
    }
    let _ = std::fs::remove_file(runtime_path());
    let tmp = std::env::temp_dir().join(format!("hc-p103-d10b-{}", std::process::id()));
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
    // 伪造一个“上次 supervisor 被强杀留下的” hc-service-svc.exe（同目录、无看门狗环境变量）
    let mut orphan = Command::new(&svc)
        .current_dir(&tmp)
        .env("HC_LAN_PORT", free_port().to_string())
        .env("HC_API_PORT", "0")
        .env("HC_GUEST_PORT", "0")
        .env_remove("HC_SUPERVISOR_HB")
        .env_remove("HC_HEARTBEAT_FILE")
        .args(["--root", &tmp.to_string_lossy()])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let orphan_pid = orphan.id();
    std::thread::sleep(Duration::from_millis(500));
    let stale = serde_json::json!({
        "v": 1, "core_addr": "", "token": "stale", "supervisor_pid": 999999,
        "children": {"service": orphan_pid}, "restarts": {"service": 0}, "updated_ms": 0
    });
    std::fs::write(runtime_path(), serde_json::to_vec(&stale).unwrap()).unwrap();

    let token = "p103-d10b-token";
    let sup = spawn_supervisor(&exe, &tmp, token, free_port()).unwrap();
    let mut guard = common::KillGuard::new(sup.id());
    let mut stack = Stack {
        sup,
        tmp: tmp.clone(),
        log: tmp.join("logs").join("supervisor.log"),
        token: token.to_string(),
    };
    let rt = wait_runtime("重启后新栈起来且 service 换新 pid", |v| {
        v["core_addr"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
            && v["children"]["service"]
                .as_u64()
                .map(|p| p != 0 && p != orphan_pid as u64)
                .unwrap_or(false)
    });
    assert!(rt["children"]["service"].as_u64().unwrap() != orphan_pid as u64);
    wait_pids_dead("启动时清理旧 service 孤儿", &[orphan_pid], 4);
    let _ = orphan.wait();
    let log = read_log(&stack.log);
    assert!(
        log.contains(&format!("清理上次残留 service pid={orphan_pid}")),
        "日志缺启动清理记录:\n{log}"
    );
    finish(&mut stack, &mut guard);
}

#[test]
#[ignore = "P10-3 D11 真机演练：缺 hc-core-svc.exe 时重试 3 次后退出码 2"]
fn p103_d11_core_failure_retries_three_times_then_exits() {
    let _lock = common::acquire_lock();
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let _ = std::fs::remove_file(runtime_path());
    let tmp = std::env::temp_dir().join(format!("hc-p103-d11-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let bindir = tmp.join("bin");
    std::fs::create_dir_all(&bindir).unwrap();
    copy_dir(
        &repo_root().join("tests/fixtures/old-data"),
        &tmp.join("data"),
    );
    std::fs::write(
        tmp.join("hc.paths.json"),
        r#"{"dataRoot":"./data","fontsRoot":"./content","assetsRoot":"./assets","legacyMediaRoot":"D:/date","uiWebRoot":"./ui-web"}"#,
    )
    .unwrap();
    // 只拷 supervisor，不拷 hc-core-svc.exe → start_core spawn 立即失败
    let fake = bindir.join("hc-supervisor.exe");
    std::fs::copy(&exe, &fake).unwrap();
    let t = Instant::now();
    let out = Command::new(&fake)
        .current_dir(&tmp)
        .args([
            "--token",
            "p103-d11-token",
            "--root",
            &tmp.to_string_lossy(),
        ])
        .output()
        .expect("运行缺 core 的 supervisor");
    let elapsed = t.elapsed();
    eprintln!(
        "D11 exit={:?} 耗时 {} ms",
        out.status.code(),
        elapsed.as_millis()
    );
    assert_eq!(out.status.code(), Some(2), "应为退出码 2（非静默挂起）");
    assert!(
        elapsed >= Duration::from_millis(2500) && elapsed <= Duration::from_secs(12),
        "应经过 3 次退避（0.3+1+2s）后退出，实际 {} ms",
        elapsed.as_millis()
    );
    let log = read_log(&tmp.join("logs").join("supervisor.log"));
    assert!(log.contains("core-svc 首次启动失败"), "{log}");
    assert!(log.contains("（1/3）"), "缺第 1 次重试失败日志:\n{log}");
    assert!(log.contains("（2/3）"), "缺第 2 次重试失败日志:\n{log}");
    assert!(log.contains("（3/3）"), "缺第 3 次重试失败日志:\n{log}");
    assert!(log.contains("supervisor 退出，子进程已清理"), "{log}");
    let _ = std::fs::remove_dir_all(&tmp);
}
