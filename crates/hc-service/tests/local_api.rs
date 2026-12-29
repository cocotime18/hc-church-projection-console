//! P8-1 第一刀：本地 API（`hc_service::api`）单测——起假 core IPC，验证 `/api/call`、`/api/help`、
//! `/api/state`、`/api/ping`、`data/api.json` 与旧 `apiHandler` 的安全/信封口径。

use hc_ipc::{IpcClient, IpcError, IpcServer};
use hc_service::{start_api, ApiCtx, CoreLink};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::RwLock;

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
async fn local_api_forwards_to_core_and_matches_old_envelope() {
    // 假 core：state / notice.set 回固定结果，其余回 E_NOT_FOUND
    let core = Arc::new(IpcServer::bind("tk-api").await.unwrap());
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
                                        inc.responder
                                            .ok(json!({"items": 3, "itemName": "来自 core"}));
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
    let cli = IpcClient::connect(&format!("127.0.0.1:{core_port}"), "tk-api", "service")
        .await
        .unwrap();
    let link: CoreLink = Arc::new(RwLock::new(Some(cli)));

    let root = std::env::temp_dir().join(format!("hc-api-local-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("plan.json"),
        json!({"name": "测试", "items": [{"name": "一"}, {"name": "二"}]}).to_string(),
    )
    .unwrap();
    let (addr, handle) = start_api(
        ApiCtx {
            data_dir: data.clone(),
            port: 0,
            core: link.clone(),
        },
        0,
    )
    .await
    .unwrap();

    // ① 写 data/api.json（旧格式 {port,host,pid,url,help,at}）
    let aj: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("api.json")).unwrap()).unwrap();
    assert_eq!(aj["port"], addr.port() as i64);
    assert_eq!(aj["host"], "127.0.0.1");
    assert_eq!(aj["pid"], std::process::id() as i64);
    assert_eq!(
        aj["url"],
        format!("http://127.0.0.1:{}/api/call", addr.port())
    );
    assert_eq!(
        aj["help"],
        format!("http://127.0.0.1:{}/api/help", addr.port())
    );
    assert!(aj["at"].as_str().unwrap().ends_with('Z'));

    // ② GET /api/ping 与 /：本地 ping（app/api/items）+ port/pid/dataDir/help
    for path in ["/api/ping", "/"] {
        let (c, b) = raw_req(addr, "GET", path, &[], "").await;
        assert_eq!(c, 200, "{path} {b}");
        let v = parse(&b);
        assert_eq!(v["ok"], true, "{path} {v}");
        assert_eq!(v["port"], addr.port() as i64);
        assert_eq!(v["pid"], std::process::id() as i64);
        assert_eq!(v["dataDir"], data.display().to_string());
        assert_eq!(v["help"], "/api/help");
        assert_eq!(v["data"]["app"], "pc-console");
        assert_eq!(v["data"]["api"], 1);
        assert_eq!(v["data"]["items"], 2, "items 读 plan.json 项数");
    }

    // ③ GET /api/help：旧 API_HELP 形状
    let (c, b) = raw_req(addr, "GET", "/api/help", &[], "").await;
    assert_eq!(c, 200, "{b}");
    let h = parse(&b);
    assert_eq!(h["ok"], true);
    assert_eq!(h["data"]["version"], 1);
    assert!(h["data"]["transport"]
        .as_str()
        .unwrap()
        .contains("/api/call"));
    let cmds = h["data"]["commands"].as_array().unwrap();
    assert_eq!(cmds.len(), 83, "commands 应列齐旧版 83 个函数名");
    assert_eq!(h["data"]["names"].as_array().unwrap().len(), 83);
    assert!(cmds.iter().any(|row| row[0] == "plan.list"));
    assert!(cmds.iter().any(|row| row[0] == "notice.get"));

    // ④ GET /api/state → 转 core `state`
    let (c, b) = raw_req(addr, "GET", "/api/state", &[], "").await;
    assert_eq!(c, 200, "{b}");
    let s = parse(&b);
    assert_eq!(s["ok"], true, "{s}");
    assert_eq!(s["data"]["items"], 3);
    assert_eq!(s["data"]["itemName"], "来自 core");

    // ⑤ POST /api/call：信封 {ms, fn, ok, data}/{ms, fn, ok:false, error, code}；args / params 都收
    let ct = [("Content-Type", "application/json")];
    let (c, b) = raw_req(
        addr,
        "POST",
        "/api/call",
        &ct,
        &json!({"fn": "notice.set", "args": {"text": "导出提醒"}}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    let r = parse(&b);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["fn"], "notice.set");
    assert!(r["ms"].is_i64(), "ms 应是数字: {r}");
    assert_eq!(r["data"]["notified"], true);
    assert_eq!(r["data"]["args"]["text"], "导出提醒", "args 原样转给 core");

    let (c, b) = raw_req(
        addr,
        "POST",
        "/api/call",
        &ct,
        &json!({"fn": "notice.set", "params": {"text": "用 params 也行"}}).to_string(),
    )
    .await;
    assert_eq!(c, 200, "{b}");
    let r = parse(&b);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["data"]["args"]["text"], "用 params 也行");

    let (_, b) = raw_req(
        addr,
        "POST",
        "/api/call",
        &ct,
        &json!({"fn": "nope.cmd"}).to_string(),
    )
    .await;
    let r = parse(&b);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["fn"], "nope.cmd");
    assert_eq!(r["code"], "E_NOT_FOUND");
    assert!(r["error"].as_str().unwrap().contains("未知命令：nope.cmd"));

    // ⑥ GET /api/call?fn=state&args=…；args 坏 JSON → 400
    let (c, b) = raw_req(addr, "GET", "/api/call?fn=state", &[], "").await;
    assert_eq!(c, 200, "{b}");
    let r = parse(&b);
    assert_eq!(r["ok"], true);
    assert_eq!(r["data"]["items"], 3);
    assert!(r["ms"].is_i64());
    let (c, b) = raw_req(
        addr,
        "GET",
        "/api/call?fn=notice.set&args=%7B%22text%22%3A%22g%22%7D",
        &[],
        "",
    )
    .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(parse(&b)["data"]["args"]["text"], "g");
    let (c, b) = raw_req(addr, "GET", "/api/call?fn=state&args=%7Bbad", &[], "").await;
    assert_eq!(c, 400, "{b}");
    assert_eq!(parse(&b)["error"], "args 不是合法 JSON");

    // ⑦ 旧 apiHandler 安全口径：POST 必须 JSON content-type（415）；坏 body 400；cross-site 403；未知路径 404
    let (c, b) = raw_req(addr, "POST", "/api/call", &[], r#"{"fn":"state"}"#).await;
    assert_eq!(c, 415, "{b}");
    assert_eq!(
        parse(&b)["error"],
        "POST 必须带 content-type: application/json"
    );
    let (c, b) = raw_req(
        addr,
        "POST",
        "/api/call",
        &[("Content-Type", "text/plain")],
        r#"{"fn":"state"}"#,
    )
    .await;
    assert_eq!(c, 415, "{b}");
    let (c, b) = raw_req(addr, "POST", "/api/call", &ct, "{bad").await;
    assert_eq!(c, 400, "{b}");
    assert_eq!(parse(&b)["error"], "body 不是合法 JSON");
    let (c, b) = raw_req(
        addr,
        "GET",
        "/api/state",
        &[("Sec-Fetch-Site", "cross-site")],
        "",
    )
    .await;
    assert_eq!(c, 403, "{b}");
    assert_eq!(parse(&b)["error"], "cross-site 请求被拒绝");
    let (c, b) = raw_req(
        addr,
        "POST",
        "/api/call",
        &[
            ("Content-Type", "application/json"),
            ("Sec-Fetch-Site", "cross-site"),
        ],
        r#"{"fn":"state"}"#,
    )
    .await;
    assert_eq!(c, 403, "{b}");
    let (c, b) = raw_req(addr, "GET", "/api/nope", &[], "").await;
    assert_eq!(c, 404, "{b}");
    let nf = parse(&b);
    assert_eq!(nf["ok"], false);
    assert_eq!(nf["error"], "未知路径：/api/nope");
    assert!(nf["hint"].as_str().unwrap().contains("/api/call"));
    // ⑦b 多实例：显式非默认端口只写 data/api-<port>.json，不覆盖主实例 api.json
    let free_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let (addr3, handle3) = start_api(
        ApiCtx {
            data_dir: data.clone(),
            port: free_port,
            core: link.clone(),
        },
        free_port,
    )
    .await
    .unwrap();
    let p3 = addr3.port();
    assert_eq!(p3, free_port, "空闲端口应一次绑上");
    let alt: Value = serde_json::from_str(
        &std::fs::read_to_string(data.join(format!("api-{p3}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(alt["port"], p3 as i64);
    assert_eq!(alt["url"], format!("http://127.0.0.1:{p3}/api/call"));
    let main_still: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("api.json")).unwrap()).unwrap();
    assert_eq!(
        main_still["port"],
        addr.port() as i64,
        "第二实例不得覆盖主实例 api.json"
    );
    handle3.abort();
    handle.abort();

    // ⑧ 没连 core：ping/help 照常，转发类命令回 {ok:false,error:"未连上 core…"}
    let data2 = root.join("data2");
    std::fs::create_dir_all(&data2).unwrap();
    let (addr2, handle2) = start_api(
        ApiCtx {
            data_dir: data2,
            port: 0,
            core: Arc::new(RwLock::new(None)),
        },
        0,
    )
    .await
    .unwrap();
    let (c, b) = raw_req(addr2, "GET", "/api/ping", &[], "").await;
    assert_eq!(c, 200);
    assert_eq!(parse(&b)["ok"], true);
    let (c, b) = raw_req(addr2, "GET", "/api/state", &[], "").await;
    assert_eq!(c, 200);
    let s = parse(&b);
    assert_eq!(s["ok"], false);
    assert!(s["error"].as_str().unwrap().contains("未连上 core"), "{s}");
    handle2.abort();

    let _ = std::fs::remove_dir_all(&root);
}
