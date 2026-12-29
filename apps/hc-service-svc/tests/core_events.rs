//! P8-6 第二刀：hc-service-svc 连 core（role service）订阅事件 → 推到 LAN（WS display / SSE buildState）。
//! 假 core 用 hc_ipc::IpcServer 起在本地，广播 StageDoc / CursorChanged 后从 LAN 侧验证页面收到推送。

use hc_ipc::{Event as IpcEvent, IpcServer};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// 返回 (状态码, 原始响应)；连不上返回 None。
fn http_get(port: u16, path: &str) -> Option<(u16, String)> {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok();
    let req = format!("GET {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).ok()?;
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())?;
    Some((code, out))
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn recv_opt(ws: &mut Ws, ms: u64) -> Option<Value> {
    use tokio_tungstenite::tungstenite::Message as WsMsg;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        match tokio::time::timeout(left, futures_util::StreamExt::next(ws)).await {
            Err(_) | Ok(None) | Ok(Some(Err(_))) => return None,
            Ok(Some(Ok(WsMsg::Text(t)))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&t) {
                    return Some(v);
                }
            }
            Ok(Some(Ok(WsMsg::Close(_)))) => return None,
            Ok(Some(Ok(_))) => {}
        }
    }
}

async fn recv_display_with_name(ws: &mut Ws, want: &str, ms: u64) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        let v = recv_opt(ws, left.as_millis().max(1) as u64).await?;
        if v.get("kind").and_then(Value::as_str) == Some("display")
            && v["payload"]["payload"]["itemName"].as_str() == Some(want)
        {
            return Some(v);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_subscribes_core_events_and_pushes_display_ws_and_sse() {
    let token = "tk-core-test";
    let core = Arc::new(IpcServer::bind(token).await.unwrap());
    let core_port = core.local_addr().port();
    // 假 core：受理 service 的 hello（accept 内建鉴权），连接挂住等请求；事件用 broadcast 推到所有连接
    {
        let core = core.clone();
        tokio::spawn(async move {
            loop {
                match core.accept().await {
                    Ok(mut conn) => {
                        tokio::spawn(async move {
                            while let Ok(Some(inc)) = conn.recv().await {
                                inc.responder.ok(json!({"ok": true}));
                            }
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        });
    }

    let dir = std::env::temp_dir().join(format!("hc-core-events-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("live-state.json"),
        json!({
            "updated": "2026-12-20T00:00:00Z",
            "payload": {"protocol": "stage.v1", "seq": 1,
                "payload": {"itemName": "核心首帧", "pageIndex": 0}}
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        data.join("plan-revision.json"),
        json!({"revision": 2}).to_string(),
    )
    .unwrap();
    let lan_port = free_port();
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

    // 等 LAN 健康（服务起来后异步连 core）
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut up = false;
    while Instant::now() < deadline {
        if let Some((code, _)) = http_get(lan_port, "/api/health") {
            if code == 200 {
                up = true;
                break;
            }
        }
        if let Ok(Some(st)) = child.try_wait() {
            panic!("service 提前退出: {st:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(up, "hc-service-svc LAN 未在 10s 内就绪");
    // 给 core_event_loop 一点时间完成 connect + subscribe
    tokio::time::sleep(Duration::from_millis(600)).await;

    // ① WS display：订阅后假 core 广播 StageDoc → 页面收到最新 live-state payload
    let (mut disp, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{lan_port}/ws?role=display"))
            .await
            .unwrap();
    let _ = recv_opt(&mut disp, 1500).await; // hello
    let init = recv_display_with_name(&mut disp, "核心首帧", 2000)
        .await
        .expect("握手 display 帧应带当前 live 首帧");
    assert_eq!(init["payload"]["seq"], 1);
    std::fs::write(
        data.join("live-state.json"),
        json!({
            "updated": "2026-12-20T00:00:01Z",
            "payload": {"protocol": "stage.v1", "seq": 2,
                "payload": {"itemName": "核心事件推来的第二帧", "pageIndex": 1}}
        })
        .to_string(),
    )
    .unwrap();
    core.broadcast(&IpcEvent::new("StageDoc", json!({"seq": 2})));
    let pushed = recv_display_with_name(&mut disp, "核心事件推来的第二帧", 2500)
        .await
        .expect("应收到 core StageDoc 触发的 display 推送");
    assert_eq!(pushed["payload"]["seq"], 2);

    // ② SSE：假 core 广播 CursorChanged → 旧提词页/手机页的 SSE 默认事件收到新 buildState
    let mut sse = tokio::net::TcpStream::connect(("127.0.0.1", lan_port))
        .await
        .unwrap();
    sse.write_all(b"GET /api/stream HTTP/1.1\r\nHost: t\r\nAccept: text/event-stream\r\n\r\n")
        .await
        .unwrap();
    let mut acc = String::new();
    {
        use tokio::io::AsyncReadExt;
        let mut buf = [0u8; 4096];
        let _ = tokio::time::timeout(Duration::from_millis(1500), sse.read(&mut buf)).await;
    }
    std::fs::write(
        data.join("prompter-state.json"),
        json!({
            "itemIndex": 0, "pageIndex": 0, "pageTotal": 1,
            "currentText": "核心事件推来的提词文字", "nextText": "",
            "currentAtItem": 0, "currentAtPage": 0, "navSeq": 1, "navSource": "console"
        })
        .to_string(),
    )
    .unwrap();
    core.broadcast(&IpcEvent::new("CursorChanged", json!({})));
    let deadline = tokio::time::Instant::now() + Duration::from_millis(2500);
    while tokio::time::Instant::now() < deadline
        && !acc.contains("\"current\":\"核心事件推来的提词文字\"")
    {
        use tokio::io::AsyncReadExt;
        let mut buf = [0u8; 4096];
        match tokio::time::timeout(Duration::from_millis(300), sse.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => acc.push_str(&String::from_utf8_lossy(&buf[..n])),
            _ => break,
        }
    }
    assert!(
        acc.contains("\"current\":\"核心事件推来的提词文字\""),
        "SSE 应收到 core CursorChanged 推送的新 buildState: {acc}"
    );
    assert!(
        !acc.contains("event: prompter"),
        "默认事件不能带命名 event: {acc}"
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
