//! P8-6 服务进程崩溃演练（真机，默认 `#[ignore]`；手动：`cargo test -p hc-supervisor --test p86_service_restart -- --ignored --nocapture`）。
//!
//! 覆盖 08 §D D5 / P8-6：强杀 `hc-service.exe` → supervisor 自动拉起新 PID → **≤1 s** 内重新绑同一 LAN 端口、
//! `/api/health` 与 `/api/state` 恢复 200、`data/lan.json` 更新为新 pid、core 进程与地址不变。
//!
//! 端口经环境变量 `HC_LAN_PORT` 传给服务子进程（supervisor spawn 子进程继承 env），避免撞本机正在跑的 9780。

mod common;

use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

fn wait_runtime(what: &str, pred: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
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
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn http_get(port: u16, path: &str) -> Option<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let req = format!("GET {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).ok()?;
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code: u16 = out
        .split_whitespace()
        .nth(1)
        .and_then(|x| x.parse().ok())
        .unwrap_or(0);
    Some((code, out))
}

fn health_ok(port: u16) -> bool {
    http_get(port, "/api/health")
        .map(|(c, b)| c == 200 && b.contains("\"ok\":true"))
        .unwrap_or(false)
}

fn read_lan(path: &Path) -> Value {
    std::fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .unwrap_or(Value::Null)
}

#[test]
#[ignore = "P8-6 真机崩溃演练：会拉起整栈进程几秒；手动 --ignored 跑"]
fn p86_kill_service_recovers_within_1s_and_rebinds_port() {
    let _lock = common::acquire_lock();
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_hc-supervisor"));
    let dir = exe.parent().unwrap().to_path_buf();
    for need in ["hc-core-svc.exe", "hc-service-svc.exe"] {
        if !dir.join(need).exists() {
            eprintln!("skip: 同目录未找到 {need}（先 cargo build --workspace）");
            return;
        }
    }
    let _ = std::fs::remove_file(runtime_path());

    let tmp = std::env::temp_dir().join(format!("hc-p86-drill-{}", std::process::id()));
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
    // 选空闲 LAN 端口，经环境变量传给服务子进程（supervisor 起子进程继承 env）
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);

    let token = "p86-drill-token";
    let mut sup = Command::new(&exe)
        .current_dir(&tmp)
        .env("HC_LAN_PORT", port.to_string())
        .env_remove("HC_EXTERNAL_PORT")
        // P8-1 第一刀：service 会顺手起本地 API 7780，演练用系统临时端口避免撞本机正在跑的 7780
        .env("HC_API_PORT", "0")
        .env("HC_GUEST_PORT", "0")
        .args(["--token", token, "--root", &tmp.to_string_lossy()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut guard = common::KillGuard::new(sup.id());

    // 1) 首启：runtime.json 有 service；lan.json 写了 pid/port；/api/health、/api/state 200
    let rt0 = wait_runtime("首启 service 子进程", |v| {
        v["children"]["service"]
            .as_u64()
            .map(|p| p != 0)
            .unwrap_or(false)
    });
    let core_pid = rt0["children"]["core"].as_u64().unwrap_or(0);
    let addr = rt0["core_addr"].as_str().unwrap_or("").to_string();
    let svc_pid0 = rt0["children"]["service"].as_u64().unwrap();
    assert_eq!(rt0["restarts"]["service"].as_u64(), Some(0));

    let lan_path = tmp.join("data").join("lan.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let lan1 = read_lan(&lan_path);
        if lan1["pid"].as_u64() == Some(svc_pid0)
            && lan1["port"].as_u64() == Some(port as u64)
            && health_ok(port)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "首启 10s 内 lan.json/监听未就绪: lan={lan1:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(health_ok(port), "首启 /api/health 应 200");
    assert!(
        http_get(port, "/api/state")
            .map(|(c, b)| c == 200 && b.contains("\"ok\":true"))
            .unwrap_or(false),
        "首启 /api/state 应 200 ok"
    );
    eprintln!("P8-6 首启 service pid {svc_pid0}，LAN 端口 {port}");

    // 2) 故障注入：强杀 hc-service.exe → supervisor 拉起新 PID → 同端口 ≤1 s 恢复
    let t0 = Instant::now();
    common::taskkill(svc_pid0 as u32);
    let rt1 = wait_runtime("service 重启（新 pid & restarts>=1）", |v| {
        v["children"]["service"]
            .as_u64()
            .map(|p| p != svc_pid0 && p != 0)
            .unwrap_or(false)
            && v["restarts"]["service"].as_u64().unwrap_or(0) >= 1
    });
    let svc_pid1 = rt1["children"]["service"].as_u64().unwrap();
    assert_ne!(svc_pid1, svc_pid0, "service 应是新进程");
    let deadline = Instant::now() + Duration::from_secs(8);
    let (rec_ms, lan2) = loop {
        let lan2 = read_lan(&lan_path);
        let lan_ok =
            lan2["pid"].as_u64() == Some(svc_pid1) && lan2["port"].as_u64() == Some(port as u64);
        if lan_ok && health_ok(port) {
            break (t0.elapsed().as_millis(), lan2);
        }
        if Instant::now() >= deadline {
            panic!("service 重启后 8s 内未恢复：lan.json={lan2:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        http_get(port, "/api/state")
            .map(|(c, b)| c == 200 && b.contains("\"ok\":true"))
            .unwrap_or(false),
        "重启后 /api/state 应恢复 200 ok"
    );
    assert_eq!(
        lan2["pid"].as_u64(),
        Some(svc_pid1),
        "lan.json 应更新新 pid"
    );
    assert_eq!(lan2["port"].as_u64(), Some(port as u64), "应重绑同一端口");
    assert_eq!(
        rt1["children"]["core"].as_u64(),
        Some(core_pid),
        "杀 service 不应影响 core"
    );
    assert_eq!(
        rt1["core_addr"].as_str(),
        Some(addr.as_str()),
        "杀 service 不应换 core 地址"
    );
    eprintln!("P8-6 杀 hc-service 恢复耗时 {rec_ms} ms（新 pid {svc_pid1}，端口 {port} 重绑成功）");
    assert!(
        rec_ms <= 1000,
        "service 恢复 {rec_ms} ms 应 ≤ 1 s（08 §D D5 / P8-6 规格）"
    );

    // 3) 清理：杀 supervisor，再按 runtime.json 把残留子进程杀掉
    let latest = read_runtime();
    let _ = sup.kill();
    let _ = sup.wait();
    if let Some(v) = latest {
        if let Some(ch) = v["children"].as_object() {
            for (_, pid) in ch {
                if let Some(pid) = pid.as_u64() {
                    common::taskkill(pid as u32);
                }
            }
        }
    }
    let _ = std::fs::remove_file(runtime_path());
    let _ = std::fs::remove_dir_all(&tmp);
    guard.disarm();
}
