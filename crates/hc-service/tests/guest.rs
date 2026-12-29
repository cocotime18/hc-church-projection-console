//! P8-3 第一刀：来宾 HTTPS 服务（`hc_service::guest`）测试——起真 LAN 网关（做 /api/pen 的 /api/step 后端）+ 来宾服务，
//! 用系统 curl（`-k` 忽略自签证书）验证：api.json 证书、health、guest 302 补令牌、旧页 1:1、favicon 204、/return、/api/pen 翻页。

use hc_service::lan::write_json_atomic;
use hc_service::{start_guest, start_lan, GuestConfig, LanConfig};
use serde_json::{json, Value};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn curl(url: &str, post: bool) -> (u16, String, Vec<u8>) {
    let mut c = Command::new("curl.exe");
    c.args(["-sk", "-i", "--max-time", "5"]);
    if post {
        c.args([
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "-d",
            "{}",
        ]);
    }
    c.arg(url);
    let out = c.output().expect("需要系统 curl.exe");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let code = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (code, text, body.into_bytes())
}

fn header_line(head: &str, name: &str) -> String {
    head.lines()
        .find(|l| {
            l.to_ascii_lowercase()
                .starts_with(&format!("{}:", name.to_ascii_lowercase()))
        })
        .map(|l| {
            l.split_once(':')
                .map(|(_, v)| v.trim().to_string())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guest_https_routes_and_pen_gateway_step() {
    let root = std::env::temp_dir().join(format!("hc-guest-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let repo_web = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("ui-web")
        .join("renderer");
    std::fs::create_dir_all(root.join("ui-web").join("renderer")).unwrap();
    for f in ["guest.html", "guest-view.html"] {
        std::fs::copy(
            repo_web.join(f),
            root.join("ui-web").join("renderer").join(f),
        )
        .unwrap();
    }
    let guest_html =
        std::fs::read(root.join("ui-web").join("renderer").join("guest.html")).unwrap();
    let view_html =
        std::fs::read(root.join("ui-web").join("renderer").join("guest-view.html")).unwrap();
    write_json_atomic(
        &data.join("lan-token.json"),
        &json!({"version": 2, "issuedAt": "x", "roles": {
            "admin": "tk-admin", "guest": "tk-guest", "display": "tk-display", "prompter": "tk-prompter"
        }}),
    )
    .unwrap();
    write_json_atomic(
        &data.join("plan.json"),
        &json!({"name": "主日", "items": [{"name": "一", "type": "text", "lines": ["甲", "乙"]}]}),
    )
    .unwrap();
    write_json_atomic(&data.join("plan-revision.json"), &json!({"revision": 1})).unwrap();
    write_json_atomic(
        &data.join("prompter-state.json"),
        &json!({"itemIndex": 0, "pageIndex": 0, "pageTotal": 2, "currentAtItem": 0, "currentAtPage": 0}),
    )
    .unwrap();

    // LAN 网关（9780 的角色；/api/pen 会带 admin 令牌去打它的 /api/step）
    let (gw, gw_handle) = start_lan(LanConfig {
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        data_dir: data.clone(),
    })
    .await
    .unwrap();
    let (ga, g_handle) = start_guest(GuestConfig {
        data_dir: data.clone(),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        gateway_port: gw.port(),
    })
    .await
    .expect("来宾服务应能启动（令牌齐 + 自签证书）");
    let base = format!("https://127.0.0.1:{}", ga.port());

    // ① 自签证书落盘 data/lan-guest-cert.json {key, cert, ip, at}
    let cert: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("lan-guest-cert.json")).unwrap())
            .unwrap();
    assert!(cert["cert"].as_str().unwrap().contains("BEGIN CERTIFICATE"));
    assert!(cert["key"].as_str().unwrap().contains("PRIVATE KEY"));
    assert!(!cert["ip"].as_str().unwrap().is_empty());
    assert!(cert["at"].as_str().unwrap().ends_with('Z'));

    // ② /api/health
    let (c, head, body) = curl(&format!("{base}/api/health"), false);
    assert_eq!(c, 200, "{head}");
    let h: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(h["ok"], true);
    assert_eq!(h["port"], ga.port() as i64);
    assert_eq!(h["guests"], 0);
    assert_eq!(h["views"], 0);
    assert!(h["host"].is_string());
    assert!(header_line(&head, "content-type").contains("application/json"));

    // ③ /guest 没带 token → 302 补 ?token=guest；带了 → 旧 guest.html 1:1
    let (c, head, _) = curl(&format!("{base}/guest"), false);
    assert_eq!(c, 302, "{head}");
    assert_eq!(header_line(&head, "location"), "/guest?token=tk-guest");
    let (c, _, body) = curl(&format!("{base}/guest?token=tk-guest"), false);
    assert_eq!(c, 200);
    assert_eq!(
        body, guest_html,
        "/guest 应逐字节等于 ui-web/renderer/guest.html"
    );
    // /guest-view(.html) → 旧 guest-view.html 1:1
    for p in ["/guest-view", "/guest-view.html"] {
        let (c, _, body) = curl(&format!("{base}{p}"), false);
        assert_eq!(c, 200, "{p}");
        assert_eq!(body, view_html, "{p} 应逐字节等于 guest-view.html");
    }

    // ④ /favicon.ico 204；未知路径 404 纯文本 Not found
    let (c, _, _) = curl(&format!("{base}/favicon.ico"), false);
    assert_eq!(c, 204);
    let (c, _, body) = curl(&format!("{base}/nope"), false);
    assert_eq!(c, 404);
    assert_eq!(String::from_utf8_lossy(&body).trim(), "Not found");

    // ⑤ /return：令牌不对 403；display 令牌 302 回网关 /display?token=display
    let (c, _, body) = curl(&format!("{base}/return?token=bad"), false);
    assert_eq!(c, 403);
    assert!(String::from_utf8_lossy(&body).contains("没有切回主屏的令牌"));
    let (c, head, _) = curl(&format!("{base}/return?token=tk-display"), false);
    assert_eq!(c, 302, "{head}");
    let loc = header_line(&head, "location");
    assert!(
        loc.contains(":") && loc.ends_with("/display?token=tk-display"),
        "loc={loc}"
    );

    // ⑥ POST /api/pen?dir=next（本机回环免令牌）→ 转网关 /api/step（admin 令牌）→ 提词状态 pageIndex 0→1
    let (c, _, body) = curl(&format!("{base}/api/pen?dir=next"), true);
    assert_eq!(c, 200, "{}", String::from_utf8_lossy(&body));
    let r: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["state"]["pageIndex"], 1, "翻页应写到网关状态: {r}");
    let (c, _, body) = curl(&format!("{base}/api/pen?dir=prev"), true);
    assert_eq!(c, 200);
    let r: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(r["state"]["pageIndex"], 0);

    // ⑦ 证书轮换（P8-3 第三刀）：同 IP 有效期内重启复用原证书；ip 变了（DHCP 换地址）→ 自动重签并更新 SAN/notAfter
    let before: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("lan-guest-cert.json")).unwrap())
            .unwrap();
    let na = before["notAfter"].as_str().expect("应写 notAfter");
    let exp = time::OffsetDateTime::parse(na, &time::format_description::well_known::Rfc3339)
        .expect("notAfter 应是 RFC3339");
    let days_left = (exp - time::OffsetDateTime::now_utc()).whole_days();
    assert!(
        (720..=731).contains(&days_left),
        "证书有效期应约 730 天，实际 {days_left} 天"
    );
    g_handle.abort();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let (_ga2, g_handle2) = start_guest(GuestConfig {
        data_dir: data.clone(),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        gateway_port: gw.port(),
    })
    .await
    .unwrap();
    let after: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("lan-guest-cert.json")).unwrap())
            .unwrap();
    assert_eq!(
        after["cert"], before["cert"],
        "有效期内且 IP 未变应复用证书"
    );
    assert_eq!(after["key"], before["key"]);
    g_handle2.abort();
    tokio::time::sleep(Duration::from_millis(80)).await;
    // 伪造 IP 变化：旧文件 ip 不是当前局域网 IP → 启动时重签
    let mut stale = after.clone();
    stale["ip"] = json!("10.99.99.99");
    write_json_atomic(&data.join("lan-guest-cert.json"), &stale).unwrap();
    let (_ga3, g_handle3) = start_guest(GuestConfig {
        data_dir: data.clone(),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        gateway_port: gw.port(),
    })
    .await
    .unwrap();
    let rotated: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("lan-guest-cert.json")).unwrap())
            .unwrap();
    assert_ne!(rotated["cert"], before["cert"], "IP 变化应自动重签证书");
    assert_ne!(rotated["ip"], "10.99.99.99", "ip 应更新为当前局域网 IP");
    assert!(rotated["notAfter"].is_string());

    g_handle3.abort();
    gw_handle.abort();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::io::stdout().flush();
}
