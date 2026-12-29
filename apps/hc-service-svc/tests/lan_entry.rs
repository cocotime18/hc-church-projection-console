//! P8-2 第二刀：hc-service-svc 真入口冒烟——起进程绑 LAN 端口、写 data/lan.json、/api/health 与 /prompter 可访问。

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn http_get(port: u16, path: &str) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).ok();
    let req = format!("GET {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

#[test]
fn lan_service_entry_binds_answers_health_and_writes_lan_json() {
    let dir = std::env::temp_dir().join(format!("hc-lan-entry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    // 找空闲端口
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let l2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let ext_port = l2.local_addr().unwrap().port();
    drop(l2);

    let mut child = Command::new(env!("CARGO_BIN_EXE_hc-service-svc"))
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--bind",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--external-port",
            &ext_port.to_string(),
            // P8-1 第一刀：本地 API 7780 用系统临时端口，避免撞本机正在跑的服务 / 多个测试并行
            "--api-port",
            "0",
            "--guest-port",
            "0",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut ready = false;
    let mut ext_ready = false;
    while Instant::now() < deadline && !(ready && ext_ready) {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(line) => {
                if line.starts_with("LAN READY") {
                    ready = true;
                }
                if line.starts_with("EXTERNAL READY") {
                    ext_ready = true;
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
    assert!(ready, "应打印 LAN READY <addr>");
    assert!(
        ext_ready,
        "应打印 EXTERNAL READY <addr>（--external-port 已给）"
    );
    // 外网入口：健康检查/只读可用，控制类 401（开放模式）
    let ext_health = http_get(ext_port, "/api/health");
    assert!(
        ext_health.starts_with("HTTP/1.1 200"),
        "外网 health 应 200: {ext_health}"
    );
    let ext_state = http_get(ext_port, "/api/state");
    assert!(
        ext_state.starts_with("HTTP/1.1 200"),
        "外网只读 /api/state 应 200: {ext_state}"
    );
    {
        use std::net::TcpStream;
        let mut s = TcpStream::connect(("127.0.0.1", ext_port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).ok();
        let body = "{\"dir\":1}";
        let req = format!("POST /api/prompter/step HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        assert!(out.starts_with("HTTP/1.1 401"), "外网入口翻页应 401: {out}");
        assert!(
            out.contains("需要提词器令牌"),
            "外网入口翻页拒绝文案: {out}"
        );
    }

    // ① /api/health
    let resp = http_get(port, "/api/health");
    assert!(resp.starts_with("HTTP/1.1 200"), "health 应 200: {resp}");
    assert!(resp.contains("\"ok\":true"), "health ok: {resp}");
    assert!(resp.contains("\"app\":\"hc7\""), "health app: {resp}");
    // ② 提词页可开（电视/手机入口）
    let page = http_get(port, "/prompter");
    assert!(page.starts_with("HTTP/1.1 200"), "页面应 200");
    assert!(page.contains("nowText"), "应返回提词页: {}", page.len());
    // ③ data/lan.json 写出（端口/url/pid）
    let lan_json = dir.join("data").join("lan.json");
    let txt = std::fs::read_to_string(&lan_json).expect("应写 data/lan.json");
    let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(v["port"], port);
    assert!(v["url"]
        .as_str()
        .unwrap()
        .contains(&format!(":{port}/prompter")));
    assert_eq!(v["pid"], child.id());
    assert_eq!(v["external"]["port"], ext_port);

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
