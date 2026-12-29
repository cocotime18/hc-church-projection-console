//! P8-3 第一刀：hc-service-svc 真入口起来宾 HTTPS 9764（--guest-port 指定空闲端口；--api-port 0 避让 7780）。
//! 验证 GUEST READY 打印 + 自签证书落盘 + https /api/health 可访问。

use serde_json::{json, Value};
use std::io::BufRead;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn curl_health(port: u16) -> Option<Value> {
    let out = Command::new("curl.exe")
        .args([
            "-sk",
            "--max-time",
            "2",
            &format!("https://127.0.0.1:{port}/api/health"),
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice::<Value>(&out.stdout).ok()
}

#[test]
fn service_entry_starts_guest_https_server_and_writes_cert() {
    let dir = std::env::temp_dir().join(format!("hc-guest-entry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("lan-token.json"),
        json!({"version": 2, "issuedAt": "x", "roles": {
            "admin": "tk-admin", "guest": "tk-guest", "display": "tk-display", "prompter": "tk-prompter"
        }})
        .to_string(),
    )
    .unwrap();
    let free = |idx: usize| -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        drop(l);
        // 两个端口别撞
        if idx == 0 {
            p
        } else {
            let l2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let p2 = l2.local_addr().unwrap().port();
            if p2 == p {
                p2.wrapping_add(1)
            } else {
                p2
            }
        }
    };
    let lan_port = free(0);
    let guest_port = free(1);
    let mut child = Command::new(env!("CARGO_BIN_EXE_hc-service-svc"))
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--bind",
            "127.0.0.1",
            "--port",
            &lan_port.to_string(),
            "--api-port",
            "0",
            "--guest-port",
            &guest_port.to_string(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            let _ = tx.send(line);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut guest_ready = false;
    let mut lan_ready = false;
    while Instant::now() < deadline && !(guest_ready && lan_ready) {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(line) => {
                if line.starts_with("LAN READY") {
                    lan_ready = true;
                }
                if line.starts_with("GUEST READY") {
                    guest_ready = true;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(Some(st)) = child.try_wait() {
                    panic!("进程提前退出: {st:?}");
                }
            }
            Err(_) => break,
        }
    }
    assert!(lan_ready, "应打印 LAN READY");
    assert!(guest_ready, "应打印 GUEST READY");

    let cert = std::fs::read_to_string(data.join("lan-guest-cert.json")).unwrap_or_default();
    assert!(cert.contains("BEGIN CERTIFICATE"), "应写自签证书: {cert}");
    let mut health = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && health.is_none() {
        health = curl_health(guest_port);
        if health.is_none() {
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    let h = health.expect("https /api/health 应可访问（-k 忽略自签）");
    assert_eq!(h["ok"], true, "{h}");
    assert_eq!(h["port"], guest_port as i64);
    assert_eq!(h["guests"], 0);
    assert_eq!(h["views"], 0);

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
