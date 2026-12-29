//! P8-6 第三刀：LAN `/api/step`、`/api/goto` 在挂上 CoreLink 后经 `IpcClient.call("nav.goto")` 同步 core 光标。
//! 假 core 用 hc_ipc::IpcServer 起在本地，记录收到的 nav.goto 参数。

use hc_ipc::IpcServer;
use hc_service::lan::write_json_atomic;
use hc_service::{start_lan_pair_handle, LanConfig};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn curl_post(url: &str, body: Option<&str>) -> (u16, Value) {
    let mut c = Command::new("curl.exe");
    c.args(["-s", "-i", "--max-time", "5", "-X", "POST"]);
    if let Some(b) = body {
        c.args(["-H", "Content-Type: application/json", "-d", b]);
    }
    c.arg(url);
    let out = c.output().expect("需要 curl.exe");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let code = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("{}");
    (code, serde_json::from_str(body).unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lan_step_goto_forward_to_core_when_attached() {
    let root = std::env::temp_dir().join(format!("hc-lan-core-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    write_json_atomic(
        &data.join("plan.json"),
        &json!({"name": "主日", "items": [
            {"name": "一", "type": "text", "lines": ["甲", "乙", "丙"]},
            {"name": "二", "type": "text", "lines": ["丁", "戊"]}
        ]}),
    )
    .unwrap();
    write_json_atomic(
        &data.join("prompter-state.json"),
        &json!({"itemIndex": 0, "pageIndex": 0, "durationSec": 300, "audience": "youth"}),
    )
    .unwrap();

    // 假 core：记录收到的 (cmd,args)，所有请求回 ok
    let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let server = Arc::new(IpcServer::bind("tk-lan-core").await.unwrap());
    let core_addr = format!("127.0.0.1:{}", server.local_addr().port());
    {
        let server = server.clone();
        let calls = calls.clone();
        tokio::spawn(async move {
            loop {
                match server.accept().await {
                    Ok(mut conn) => {
                        let calls = calls.clone();
                        tokio::spawn(async move {
                            while let Ok(Some(inc)) = conn.recv().await {
                                let cmd = inc.req.cmd.clone();
                                let args = inc.req.args.clone();
                                calls.lock().unwrap().push((cmd, args));
                                // 模拟 core：真实 core-svc 会写 prompter-state.json；这里只回 ok
                                inc.responder.ok(json!({"ok": true}));
                            }
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        });
    }
    let cli = hc_ipc::IpcClient::connect(&core_addr, "tk-lan-core", "service")
        .await
        .expect("连假 core");

    let (addr, _ext, handle, lan) = start_lan_pair_handle(
        LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: data.clone(),
        },
        0,
    )
    .await
    .unwrap();
    assert!(calls.lock().unwrap().is_empty());
    // 未挂 core：不转 core（现有本地回落路径已由其他测试覆盖）
    let base = format!("http://127.0.0.1:{}", addr.port());
    let (c, v) = curl_post(&format!("{base}/api/step?dir=next"), None);
    assert_eq!(c, 200, "{v}");
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["state"]["pageIndex"], 1, "{v}");
    assert!(calls.lock().unwrap().is_empty(), "未 attach 不应调 core");

    // 挂上 CoreLink（和 service-svc 实际接线同一路径）：step 会先调 core nav.goto
    lan.attach_core(Arc::new(tokio::sync::RwLock::new(Some(cli))));
    let (c, v) = curl_post(&format!("{base}/api/step?dir=next"), None);
    assert_eq!(c, 200, "{v}");
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["state"]["pageIndex"], 2, "{v}");
    {
        let cs = calls.lock().unwrap();
        assert_eq!(cs.len(), 1, "step 应调用一次 core: {cs:?}");
        assert_eq!(cs[0].0, "nav.goto");
        assert_eq!(cs[0].1["item"], 0);
        assert_eq!(cs[0].1["page"], 2);
    }
    // step 到末页再 next → 跨项：item 1 page 0，经 core nav.goto {item:1,page:0}
    let (c, v) = curl_post(&format!("{base}/api/step?dir=next"), None);
    assert_eq!(c, 200, "{v}");
    assert_eq!(v["state"]["itemIndex"], 1, "{v}");
    assert_eq!(v["state"]["pageIndex"], 0, "{v}");
    {
        let cs = calls.lock().unwrap();
        assert_eq!(cs.len(), 2);
        assert_eq!(cs[1].1["item"], 1);
        assert_eq!(cs[1].1["page"], 0);
    }
    // /api/goto {index,pageIndex} → core nav.goto {item:1,page:1}
    let (c, v) = curl_post(
        &format!("{base}/api/goto"),
        Some(r#"{"index":1,"pageIndex":1,"durationSec":60}"#),
    );
    assert_eq!(c, 200, "{v}");
    assert_eq!(v["state"]["itemIndex"], 1, "{v}");
    assert_eq!(v["state"]["pageIndex"], 1, "{v}");
    assert_eq!(v["state"]["durationSec"], 60);
    {
        let cs = calls.lock().unwrap();
        assert_eq!(cs.len(), 3);
        assert_eq!(cs[2].0, "nav.goto");
        assert_eq!(cs[2].1["item"], 1);
        assert_eq!(cs[2].1["page"], 1);
    }

    handle.abort();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let _ = std::fs::remove_dir_all(&root);
}
