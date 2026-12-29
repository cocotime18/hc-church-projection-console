//! P8-3 第二刀：来宾 WSS `/ws` 信令自动化测试（TLS 客户端用 rustls dangerous-accept 自签证书，
//! WebSocket 用 tokio-tungstenite `client_async` 跑在 TLS 流上），逐条对照旧 guest-server.js 的信令行为。

use futures_util::StreamExt;
use hc_service::lan::write_json_atomic;
use hc_service::{start_guest, GuestConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, SignatureScheme};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as WsMsg;

#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

type Wss = tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;

async fn wss_connect(
    host: &str,
    port: u16,
    role: &str,
    token: &str,
) -> Result<Wss, tokio_tungstenite::tungstenite::Error> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
        .with_no_client_auth();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(cfg));
    let tcp = TcpStream::connect((host, port)).await.unwrap();
    let name = ServerName::try_from("localhost").unwrap();
    let stream = tls.connect(name, tcp).await.unwrap();
    let url = format!("ws://{host}:{port}/ws?role={role}&token={token}");
    let (ws, _) = tokio_tungstenite::client_async(url, stream).await?;
    Ok(ws)
}

async fn recv_opt(ws: &mut Wss, ms: u64) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        match tokio::time::timeout(left, ws.next()).await {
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

async fn recv_kind(ws: &mut Wss, kind: &str, ms: u64) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!left.is_zero(), "等不到 WSS 帧 kind={kind}");
        let v = recv_opt(ws, left.as_millis().max(1) as u64)
            .await
            .expect("WSS 提前关闭");
        if v.get("kind").and_then(Value::as_str) == Some(kind) {
            return v;
        }
    }
}

async fn send(ws: &mut Wss, v: Value) {
    use futures_util::SinkExt;
    ws.send(WsMsg::Text(v.to_string())).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guest_wss_signaling_offer_answer_ice_stop_and_auth() {
    let root = std::env::temp_dir().join(format!("hc-guest-ws-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    std::fs::create_dir_all(&data).unwrap();
    write_json_atomic(
        &data.join("lan-token.json"),
        &json!({"version": 2, "issuedAt": "x", "roles": {
            "admin": "tk-admin", "guest": "tk-guest", "display": "tk-display", "prompter": "tk-prompter"
        }}),
    )
    .unwrap();
    let (ga, handle) = start_guest(GuestConfig {
        data_dir: data.clone(),
        bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        port: 0,
        gateway_port: 9780,
    })
    .await
    .expect("start_guest");
    let port = ga.port();

    // ① 鉴权（对照旧 roleOf/canRole）：本机回环=local 免令牌，但 role 不在 guest/display → 仍 401；
    //    非回环地址（局域网 IP）错 token → 401。
    assert!(
        wss_connect("127.0.0.1", port, "bogus", "tk-guest")
            .await
            .is_err(),
        "错 role 应 401"
    );
    if let Some(ip) = hc_service::lan::local_ip() {
        let ip = ip.to_string();
        if ip != "127.0.0.1" {
            assert!(
                wss_connect(&ip, port, "guest", "bad-token").await.is_err(),
                "非回环错 token 应 401"
            );
            assert!(
                wss_connect(&ip, port, "guest", "tk-guest").await.is_ok(),
                "非回环 guest 令牌应能握手"
            );
        }
    }

    // ② display 先连：hello(display, guestOnline=false)
    let mut disp1 = wss_connect("127.0.0.1", port, "display", "tk-display")
        .await
        .unwrap();
    let h = recv_kind(&mut disp1, "hello", 1500).await;
    assert_eq!(h["role"], "display");
    assert_eq!(h["guestOnline"], false);

    // ③ guest 连上：guest 收 hello(viewOnline=true)；display 收 guest-state online=true
    let mut guest = wss_connect("127.0.0.1", port, "guest", "tk-guest")
        .await
        .unwrap();
    let h = recv_kind(&mut guest, "hello", 1500).await;
    assert_eq!(h["role"], "guest");
    assert_eq!(h["viewOnline"], true);
    let gs = recv_kind(&mut disp1, "guest-state", 1500).await;
    assert_eq!(gs["online"], true);

    // ④ ping → pong
    send(&mut guest, json!({"type": "ping"})).await;
    assert_eq!(recv_kind(&mut guest, "pong", 1500).await["kind"], "pong");

    // ⑤ guest offer → display 收到 {kind:"guest",type:"offer",sdp}; 后连上的 display2 收到 hello + lastOffer 重放
    send(&mut guest, json!({"type": "offer", "sdp": "SDP-OFFER-1"})).await;
    let off = recv_kind(&mut disp1, "guest", 1500).await;
    assert_eq!(off["type"], "offer");
    assert_eq!(off["sdp"], "SDP-OFFER-1");
    let mut disp2 = wss_connect("127.0.0.1", port, "display", "tk-display")
        .await
        .unwrap();
    let h2 = recv_kind(&mut disp2, "hello", 1500).await;
    assert_eq!(h2["role"], "display");
    assert_eq!(h2["guestOnline"], true);
    let replay = recv_kind(&mut disp2, "guest", 1500).await;
    assert_eq!(replay["type"], "offer");
    assert_eq!(replay["sdp"], "SDP-OFFER-1");

    // ⑥ display answer → guest 收到 {kind:"answer",type:"answer",sdp}
    send(&mut disp1, json!({"type": "answer", "sdp": "SDP-ANSWER-1"})).await;
    let ans = recv_kind(&mut guest, "answer", 1500).await;
    assert_eq!(ans["type"], "answer");
    assert_eq!(ans["sdp"], "SDP-ANSWER-1");

    // ⑦ ICE 双向：guest→display（kind:"guest", type:"ice"）；display→guest（kind:"ice", type:"ice"）
    send(
        &mut guest,
        json!({"type": "ice", "candidate": {"candidate": "g-cand"}}),
    )
    .await;
    let ic = recv_kind(&mut disp1, "guest", 1500).await;
    assert_eq!(ic["type"], "ice");
    assert_eq!(ic["candidate"]["candidate"], "g-cand");
    send(
        &mut disp2,
        json!({"type": "ice", "candidate": {"candidate": "d-cand"}}),
    )
    .await;
    let ic2 = recv_kind(&mut guest, "ice", 1500).await;
    assert_eq!(ic2["type"], "ice");
    assert_eq!(ic2["candidate"]["candidate"], "d-cand");

    // ⑧ display stop → guest 收 {kind:"stop",type:"stop"}；display 收 {kind:"guest",type:"stop"}；lastOffer 清掉
    send(&mut disp1, json!({"type": "stop"})).await;
    let st = recv_kind(&mut guest, "stop", 1500).await;
    assert_eq!(st["type"], "stop");
    let st_view = recv_kind(&mut disp1, "guest", 1500).await;
    assert_eq!(st_view["type"], "stop");
    let _ = recv_kind(&mut disp2, "guest", 1500).await; // disp2 也收到 stop

    // ⑨ 新 display3 连上：不应再收到 offer 重放（lastOffer 已清）
    let mut disp3 = wss_connect("127.0.0.1", port, "display", "tk-display")
        .await
        .unwrap();
    let _ = recv_kind(&mut disp3, "hello", 1500).await;
    assert!(
        recv_opt(&mut disp3, 400).await.is_none(),
        "stop 后 lastOffer 应清空，不该再重放 offer"
    );

    // ⑩ guest 断开 → display 收 guest-state online=false；display 断开 → 其余 guest 收 view-state
    drop(guest);
    let off_msg = recv_kind(&mut disp1, "guest-state", 2000).await;
    assert_eq!(off_msg["online"], false);
    drop(disp1);
    drop(disp2);
    drop(disp3);

    handle.abort();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_dir_all(&root);
}
