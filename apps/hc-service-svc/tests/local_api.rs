//! P8-1 第一刀：hc-service-svc 真入口带 `--core/--token/--api-port 0` 起本地 API，
//! 验证 `data/api.json` 落盘、`/api/ping`、`/api/help`、`/api/state`、`POST /api/call` 经 service 转 core IPC。

use hc_ipc::{IpcError, IpcServer};
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn raw_req(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf).await;
    let text = String::from_utf8_lossy(&buf).to_string();
    let code = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    let body = text
        .split("\r\n\r\n")
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string();
    (code, body)
}

fn parse(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_entry_serves_local_api_and_forwards_call_to_core() {
    let token = "tk-local-api";
    let core = Arc::new(IpcServer::bind(token).await.unwrap());
    let core_port = core.local_addr().port();
    {
        let core = core.clone();
        tokio::spawn(async move {
            loop {
                match core.accept().await {
                    Ok(mut conn) => {
                        tokio::spawn(async move {
                            while let Ok(Some(inc)) = conn.recv().await {
                                match inc.req.cmd.as_str() {
                                    "state" => {
                                        inc.responder.ok(
                                            json!({"items": 3, "itemName": "API 转发到的 core"}),
                                        );
                                    }
                                    "notice.set" => {
                                        let args = inc.req.args.clone();
                                        inc.responder.ok(json!({"notified": true, "args": args}));
                                    }
                                    other => {
                                        inc.responder.err(IpcError::new(
                                            "E_NOT_FOUND",
                                            format!("未知命令：{other}"),
                                        ));
                                    }
                                }
                            }
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        });
    }

    let dir = std::env::temp_dir().join(format!("hc-local-api-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("plan.json"),
        json!({"name": "测试", "items": [{"name": "一"}, {"name": "二"}, {"name": "三"}]})
            .to_string(),
    )
    .unwrap();
    let lan_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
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
            "0",
            "--core",
            &format!("127.0.0.1:{core_port}"),
            "--token",
            token,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    // 等 data/api.json 落盘
    let api_file = data.join("api.json");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut aj = Value::Null;
    while Instant::now() < deadline {
        if let Ok(raw) = std::fs::read_to_string(&api_file) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                aj = v;
                break;
            }
        }
        if let Ok(Some(st)) = child.try_wait() {
            panic!("service 提前退出: {st:?}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(aj["port"].as_u64().is_some(), "api.json 未写入: {aj}");
    let api_port = aj["port"].as_u64().unwrap() as u16;
    assert_eq!(aj["host"], "127.0.0.1");
    assert_eq!(aj["pid"], child.id() as i64);
    assert_eq!(aj["url"], format!("http://127.0.0.1:{api_port}/api/call"));
    assert_eq!(aj["help"], format!("http://127.0.0.1:{api_port}/api/help"));
    assert!(aj["at"].as_str().unwrap().ends_with('Z'));
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], api_port));

    // 等 service 异步连上 core（core_event_loop 里放 CoreLink）
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut state_ok = false;
    let mut last_state = Value::Null;
    while Instant::now() < deadline {
        let (c, b) = raw_req(addr, "GET", "/api/state", &[], "").await;
        if c == 200 {
            let v = parse(&b);
            if v["ok"] == true {
                last_state = v;
                state_ok = true;
                break;
            }
            last_state = v;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert!(state_ok, "GET /api/state 应转发 core 成功: {last_state}");
    assert_eq!(last_state["data"]["items"], 3);
    assert_eq!(last_state["data"]["itemName"], "API 转发到的 core");

    let (c, b) = raw_req(addr, "GET", "/api/ping", &[], "").await;
    assert_eq!(c, 200, "{b}");
    let p = parse(&b);
    assert_eq!(p["ok"], true);
    assert_eq!(p["port"], api_port as i64);
    assert_eq!(p["pid"], child.id() as i64);
    assert_eq!(p["data"]["items"], 3, "ping.items 读 plan.json 项数");

    let (c, b) = raw_req(addr, "GET", "/api/help", &[], "").await;
    assert_eq!(c, 200, "{b}");
    let h = parse(&b);
    assert_eq!(h["ok"], true);
    assert!(h["data"]["commands"].as_array().unwrap().len() >= 20);

    // POST /api/call 真转 core
    let (c, b) = raw_req(
        addr,
        "POST",
        "/api/call",
        &[("Content-Type", "application/json")],
        &json!({"fn": "notice.set", "args": {"text": "API e2e"}}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    let r = parse(&b);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["fn"], "notice.set");
    assert_eq!(r["data"]["notified"], true);
    assert_eq!(r["data"]["args"]["text"], "API e2e");

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
