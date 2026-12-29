//! P8-3 第一刀：来宾屏幕共享服务（HTTPS 9764，自签证书）——对照旧 `tools/guest-server.js`（251 行）逐路由移植：
//! - `GET /api/health` → `{ok, port, host, guests, views}`
//! - `POST /api/pen?dir=prev|next`：来宾/接收端翻页（校验 guest/display/admin 令牌或本机回环）→ 转 LAN 网关 `POST /api/step`
//! - `GET /return?token=`：display/admin 令牌才放行 → 302 回 LAN 投屏页 `/display?token=<display>`
//! - `GET /guest`、`/guest.html`：无 token 时 302 补 `?token=<guest>`；发旧版 `ui-web/renderer/guest.html`（1:1，no-store）
//! - `GET /guest-view`、`/guest-view.html`：发旧版 `ui-web/renderer/guest-view.html`
//! - `GET /favicon.ico` → 204；其余 404 纯文本 `Not found`
//! - `GET /ws?role=guest|display&token=`（WSS，axum ws）：offer/answer/ICE/stop/ping 信令；
//!   guest→views 广播、view→guests 广播；`lastOffer` 重放给后连上的 display；上下线广播 `guest-state/view-state`。
//! - 证书：`data/lan-guest-cert.json` `{key, cert, ip, at}`（没坏就复用；没有就用 rcgen 生成 IP+主机名 SAN 自签，写盘）。

use crate::lan::local_ip;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{broadcast, Mutex};

/// 旧版来宾端口（`config/ports.js` 的 guest）。
pub const GUEST_PORT: u16 = 9774;
/// 自签证书文件（旧结构 `{key, cert, ip, at}`）。
pub const FILE_GUEST_CERT: &str = "lan-guest-cert.json";

/// 来宾服务配置。
#[derive(Clone, Debug)]
pub struct GuestConfig {
    pub data_dir: PathBuf,
    pub bind: IpAddr,
    pub port: u16,
    /// LAN 网关端口（默认 9780；`/api/pen` 转 `/api/step`、`/return` 指回 `/display` 用）。
    pub gateway_port: u16,
}

#[derive(Clone)]
struct GState {
    data_dir: PathBuf,
    gateway_port: u16,
    port: u16,
    tx: broadcast::Sender<String>,
    inner: Arc<Mutex<GInner>>,
}

#[derive(Default)]
struct GInner {
    guests: usize,
    views: usize,
    last_offer: Option<Value>,
}

fn load_roles(data_dir: &Path) -> Map<String, Value> {
    std::fs::read(data_dir.join("lan-token.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("roles").and_then(Value::as_object).cloned())
        .unwrap_or_default()
}

fn role_token(roles: &Map<String, Value>, role: &str) -> String {
    roles
        .get(role)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// 旧 `roleOf`：本机回环 = `local`；否则按 `?token=` 对 `display/guest/admin/prompter` 四个角色。
fn token_role(roles: &Map<String, Value>, peer: &SocketAddr, token: &str) -> &'static str {
    if peer.ip().is_loopback() {
        return "local";
    }
    if token.is_empty() {
        return "";
    }
    for role in ["display", "guest", "admin", "prompter"] {
        if roles.get(role).and_then(Value::as_str) == Some(token) {
            return role;
        }
    }
    ""
}

/// 旧 `canRole`：`local`/`admin` 要啥给啥；其余角色只放行同名 wanted。
fn can_role(
    roles: &Map<String, Value>,
    peer: &SocketAddr,
    q: &HashMap<String, String>,
    wanted: &str,
) -> bool {
    let token = q.get("token").map(String::as_str).unwrap_or("");
    let r = token_role(roles, peer, token);
    if r.is_empty() {
        return false;
    }
    r == "admin" || r == "local" || r == wanted
}

fn json_resp(code: StatusCode, v: &Value) -> Response {
    (
        code,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        v.to_string(),
    )
        .into_response()
}

fn text_resp(code: StatusCode, msg: &'static str) -> Response {
    (
        code,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        msg,
    )
        .into_response()
}

fn redirect(loc: String) -> Response {
    let mut r = StatusCode::FOUND.into_response();
    if let Ok(v) = HeaderValue::from_str(&loc) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r
}

fn project_root(data_dir: &Path) -> PathBuf {
    data_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| data_dir.to_path_buf())
}

fn serve_ui_page(data_dir: &Path, name: &str) -> Response {
    let path = project_root(data_dir)
        .join("ui-web")
        .join("renderer")
        .join(name);
    match std::fs::read(&path) {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => text_resp(StatusCode::NOT_FOUND, "Not found"),
    }
}

fn broadcast(st: &GState, audience: &str, v: &Value) {
    let _ = st.tx.send(format!("{audience}\n{v}"));
}

/// 证书：优先复用 `data/lan-guest-cert.json`；没有/坏了用 rcgen 生成（IP + 主机名 SAN）并原子写盘。
/// 自签证书有效期（天）：与旧版 `selfsigned.generate({days:730})` 对齐。
const CERT_DAYS: i64 = 730;
/// 到期前多少天自动轮换（留足重新信任的时间）。
const CERT_RENEW_BEFORE_DAYS: i64 = 30;

fn parse_rfc3339(s: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
}

/// 旧证书是否该换：局域 IP 变了（SAN 不匹配浏览器会拒连）、已过期/30 天内到期、缺有效期信息。
/// 有效期取 `notAfter`，老文件没有就按 `at + 730 天` 估算。
fn cert_needs_renew(v: &Value, cur_ip: &str, now: time::OffsetDateTime) -> bool {
    if v["ip"].as_str() != Some(cur_ip) {
        return true;
    }
    let exp = v["notAfter"].as_str().and_then(parse_rfc3339).or_else(|| {
        v["at"]
            .as_str()
            .and_then(parse_rfc3339)
            .map(|at| at + time::Duration::days(CERT_DAYS))
    });
    match exp {
        Some(e) => e <= now + time::Duration::days(CERT_RENEW_BEFORE_DAYS),
        None => true,
    }
}

fn ensure_cert(data_dir: &Path) -> Result<(String, String), String> {
    let file = data_dir.join(FILE_GUEST_CERT);
    let ip = local_ip()
        .map(|i| i.to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let now = time::OffsetDateTime::now_utc();
    if let Ok(raw) = std::fs::read(&file) {
        if let Ok(v) = serde_json::from_slice::<Value>(&raw) {
            if let (Some(k), Some(c)) = (v["key"].as_str(), v["cert"].as_str()) {
                if !k.is_empty() && !c.is_empty() && !cert_needs_renew(&v, &ip, now) {
                    return Ok((c.to_string(), k.to_string()));
                }
            }
        }
    }
    // 轮换/新签：730 天有效期、SAN = 当前局域网 IP + 主机名
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "hc-guest".to_string());
    let mut params = rcgen::CertificateParams::new(vec![ip.clone(), host.clone()])
        .map_err(|e| format!("生成自签证书失败: {e}"))?;
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(CERT_DAYS);
    let key_pair = rcgen::KeyPair::generate().map_err(|e| format!("生成证书私钥失败: {e}"))?;
    let cert = params
        .self_signed(&key_pair)
        .map_err(|e| format!("自签证书签名失败: {e}"))?;
    let cert_pem = cert.pem();
    let key_pem = key_pair.serialize_pem();
    let not_after = (now + time::Duration::days(CERT_DAYS))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();
    let out = json!({
        "key": key_pem,
        "cert": cert_pem,
        "ip": ip,
        "at": hc_base::time::now_iso(),
        "notAfter": not_after,
    });
    let _ = crate::lan::write_json_atomic(&file, &out);
    Ok((cert_pem, key_pem))
}

async fn handle_health(State(st): State<GState>) -> Response {
    let (guests, views) = {
        let g = st.inner.lock().await;
        (g.guests, g.views)
    };
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "hc".to_string());
    json_resp(
        StatusCode::OK,
        &json!({"ok": true, "port": st.port, "host": host, "guests": guests, "views": views}),
    )
}

async fn gateway_step(st: &GState, dir: &str) -> Result<(u16, Value), String> {
    let roles = load_roles(&st.data_dir);
    let token = role_token(&roles, "admin");
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", st.gateway_port))
        .await
        .map_err(|e| e.to_string())?;
    let req = format!(
        "POST /api/step?dir={dir}&token={token} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    s.write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(502);
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").trim();
    let v: Value = serde_json::from_str(body)
        .unwrap_or_else(|_| json!({"ok": false, "error": "网关返回不是 JSON"}));
    Ok((status, v))
}

async fn handle_pen(
    State(st): State<GState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let roles = load_roles(&st.data_dir);
    if !(can_role(&roles, &peer, &q, "guest") || can_role(&roles, &peer, &q, "display")) {
        return json_resp(
            StatusCode::UNAUTHORIZED,
            &json!({"ok": false, "error": "缺少或错误的来宾/接收令牌"}),
        );
    }
    let dir = if q.get("dir").map(|s| s == "prev").unwrap_or(false) {
        "prev"
    } else {
        "next"
    };
    match gateway_step(&st, dir).await {
        Ok((code, data)) => json_resp(
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY),
            &data,
        ),
        Err(e) => json_resp(
            StatusCode::BAD_GATEWAY,
            &json!({"ok": false, "error": format!("9080 翻页失败：{e}")}),
        ),
    }
}

async fn handle_return(
    State(st): State<GState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let roles = load_roles(&st.data_dir);
    let display = role_token(&roles, "display");
    let admin = role_token(&roles, "admin");
    let token = q.get("token").map(String::as_str).unwrap_or("");
    if token.is_empty() || (token != display && token != admin) {
        return text_resp(StatusCode::FORBIDDEN, "没有切回主屏的令牌");
    }
    let ip = local_ip()
        .map(|i| i.to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    redirect(format!(
        "http://{ip}:{}/display?token={}",
        st.gateway_port, display
    ))
}

async fn handle_guest(
    State(st): State<GState>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !q.get("token").map(|t| !t.is_empty()).unwrap_or(false) {
        let roles = load_roles(&st.data_dir);
        let guest = role_token(&roles, "guest");
        return redirect(format!("/guest?token={guest}"));
    }
    serve_ui_page(&st.data_dir, "guest.html")
}

async fn handle_guest_view(State(st): State<GState>) -> Response {
    serve_ui_page(&st.data_dir, "guest-view.html")
}

async fn handle_ws(
    ws: WebSocketUpgrade,
    State(st): State<GState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let wanted = q.get("role").map(String::as_str).unwrap_or("");
    let role: &'static str = match wanted {
        "guest" => "guest",
        "display" => "display",
        _ => return text_resp(StatusCode::UNAUTHORIZED, "Unauthorized"),
    };
    let roles = load_roles(&st.data_dir);
    if !can_role(&roles, &peer, &q, role) {
        return text_resp(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    ws.on_upgrade(move |socket| handle_ws_conn(socket, st, role))
}

async fn ws_send(sink: &mut SplitSink<WebSocket, Message>, v: &Value) {
    let _ = sink.send(Message::Text(v.to_string())).await;
}

async fn ws_handle_text(
    st: &GState,
    role: &str,
    text: &str,
    sink: &mut SplitSink<WebSocket, Message>,
) {
    let m: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let typ = m.get("type").and_then(Value::as_str).unwrap_or("");
    if typ.is_empty() {
        return;
    }
    if role == "guest" {
        match typ {
            "offer" => {
                if let Some(sdp) = m.get("sdp").filter(|v| v.is_string()) {
                    let offer = json!({"type": "offer", "sdp": sdp});
                    st.inner.lock().await.last_offer = Some(offer);
                    broadcast(
                        st,
                        "display",
                        &json!({"kind": "guest", "type": "offer", "sdp": sdp}),
                    );
                }
            }
            "ice" => {
                if let Some(c) = m.get("candidate") {
                    broadcast(
                        st,
                        "display",
                        &json!({"kind": "guest", "type": "ice", "candidate": c}),
                    );
                }
            }
            "stop" => {
                st.inner.lock().await.last_offer = None;
                broadcast(st, "display", &json!({"kind": "guest", "type": "stop"}));
            }
            "ping" => ws_send(sink, &json!({"kind": "pong"})).await,
            _ => {}
        }
    } else {
        match typ {
            "answer" => {
                if let Some(sdp) = m.get("sdp").filter(|v| v.is_string()) {
                    broadcast(
                        st,
                        "guest",
                        &json!({"kind": "answer", "type": "answer", "sdp": sdp}),
                    );
                }
            }
            "ice" => {
                if let Some(c) = m.get("candidate") {
                    broadcast(
                        st,
                        "guest",
                        &json!({"kind": "ice", "type": "ice", "candidate": c}),
                    );
                }
            }
            "stop" => {
                st.inner.lock().await.last_offer = None;
                broadcast(st, "guest", &json!({"kind": "stop", "type": "stop"}));
                broadcast(st, "display", &json!({"kind": "guest", "type": "stop"}));
            }
            "ping" => ws_send(sink, &json!({"kind": "pong"})).await,
            _ => {}
        }
    }
}

async fn handle_ws_conn(socket: WebSocket, st: GState, role: &'static str) {
    let mut rx = st.tx.subscribe();
    let (mut sink, mut stream) = socket.split();
    let mut last_offer: Option<Value> = None;
    if role == "guest" {
        let view_online = {
            let mut g = st.inner.lock().await;
            g.guests += 1;
            g.views > 0
        };
        ws_send(
            &mut sink,
            &json!({"kind": "hello", "role": "guest", "viewOnline": view_online}),
        )
        .await;
        broadcast(
            &st,
            "display",
            &json!({"kind": "guest-state", "online": true}),
        );
    } else {
        let guest_online = {
            let mut g = st.inner.lock().await;
            g.views += 1;
            g.guests > 0
        };
        ws_send(
            &mut sink,
            &json!({"kind": "hello", "role": "display", "guestOnline": guest_online}),
        )
        .await;
        broadcast(&st, "guest", &json!({"kind": "view-state", "online": true}));
        last_offer = st.inner.lock().await.last_offer.clone();
        if let Some(offer) = &last_offer {
            ws_send(
                &mut sink,
                &json!({"kind": "guest", "type": "offer", "sdp": offer["sdp"].clone()}),
            )
            .await;
        }
    }
    loop {
        tokio::select! {
            msg = stream.next() => {
                match msg {
                    Some(Ok(Message::Text(t))) => ws_handle_text(&st, role, &t, &mut sink).await,
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
            b = rx.recv() => {
                match b {
                    Ok(s) => {
                        if let Some((aud, rest)) = s.split_once('\n') {
                            if aud == role {
                                let _ = sink.send(Message::Text(rest.to_string())).await;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => break,
                }
            }
        }
    }
    if role == "guest" {
        let _ = last_offer.take();
        let mut g = st.inner.lock().await;
        g.guests = g.guests.saturating_sub(1);
        g.last_offer = None;
        drop(g);
        broadcast(
            &st,
            "display",
            &json!({"kind": "guest-state", "online": false}),
        );
    } else {
        let guest_online = {
            let mut g = st.inner.lock().await;
            g.views = g.views.saturating_sub(1);
            g.guests > 0
        };
        broadcast(
            &st,
            "guest",
            &json!({"kind": "view-state", "online": guest_online}),
        );
    }
}

async fn fallback() -> Response {
    text_resp(StatusCode::NOT_FOUND, "Not found")
}

fn router(st: GState) -> Router {
    Router::new()
        .route("/api/health", get(handle_health))
        .route("/api/pen", post(handle_pen))
        .route("/return", get(handle_return))
        .route("/guest", get(handle_guest))
        .route("/guest.html", get(handle_guest))
        .route("/guest-view", get(handle_guest_view))
        .route("/guest-view.html", get(handle_guest_view))
        .route("/ws", get(handle_ws))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .fallback(fallback)
        .with_state(st)
}

/// 起来宾 HTTPS 服务（自签）。缺 `lan-token.json` 的 guest/display 令牌时直接报错（旧版同义）。
pub async fn start_guest(
    cfg: GuestConfig,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), String> {
    let roles = load_roles(&cfg.data_dir);
    if role_token(&roles, "guest").is_empty() || role_token(&roles, "display").is_empty() {
        return Err("data/lan-token.json 缺少 guest/display 令牌".to_string());
    }
    // rustls 0.23 需要进程里装一次加密后端（ring，避免 aws-lc 构建链；ring 在 0.23.49 被标 deprecated 但仍可用）
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (cert, key) = ensure_cert(&cfg.data_dir)?;
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(cert.into_bytes(), key.into_bytes())
        .await
        .map_err(|e| format!("TLS 配置失败: {e}"))?;
    let listener = std::net::TcpListener::bind(SocketAddr::new(cfg.bind, cfg.port))
        .map_err(|e| format!("绑定 {}:{} 失败: {e}", cfg.bind, cfg.port))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let _ = listener.set_nonblocking(true);
    let (tx, _) = broadcast::channel::<String>(128);
    let st = GState {
        data_dir: cfg.data_dir.clone(),
        gateway_port: cfg.gateway_port,
        port: addr.port(),
        tx,
        inner: Arc::new(Mutex::new(GInner::default())),
    };
    let app = router(st);
    let handle = tokio::spawn(async move {
        let _ = axum_server::from_tcp_rustls(listener, tls)
            .serve(app.into_make_service_with_connect_info::<SocketAddr>())
            .await;
    });
    Ok((addr, handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt_t(t: time::OffsetDateTime) -> String {
        t.format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    }

    #[test]
    fn cert_rotation_policy_ip_change_expiry_and_legacy_fallback() {
        let now = time::OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let ip = "192.168.1.50";
        // 同 IP + 100 天后到期 → 复用
        let ok = json!({"ip": ip, "notAfter": fmt_t(now + time::Duration::days(100))});
        assert!(!cert_needs_renew(&ok, ip, now));
        // 同 IP 但 30 天内到期 / 已过期 → 轮换
        let soon = json!({"ip": ip, "notAfter": fmt_t(now + time::Duration::days(10))});
        assert!(cert_needs_renew(&soon, ip, now));
        let expired = json!({"ip": ip, "notAfter": fmt_t(now - time::Duration::days(1))});
        assert!(cert_needs_renew(&expired, ip, now));
        // 局域网 IP 变了（DHCP 换地址）→ 轮换，SAN 跟上新 IP
        assert!(cert_needs_renew(&ok, "192.168.1.99", now));
        // 第一刀生成的老文件没有 notAfter：按 at + 730 天估算
        let legacy_fresh = json!({"ip": ip, "at": fmt_t(now - time::Duration::days(100))});
        assert!(!cert_needs_renew(&legacy_fresh, ip, now));
        let legacy_old = json!({"ip": ip, "at": fmt_t(now - time::Duration::days(720))});
        assert!(cert_needs_renew(&legacy_old, ip, now));
        // 缺任何有效期信息 → 轮换
        assert!(cert_needs_renew(&json!({"ip": ip}), ip, now));
        assert!(cert_needs_renew(&json!({}), ip, now));
    }
}
