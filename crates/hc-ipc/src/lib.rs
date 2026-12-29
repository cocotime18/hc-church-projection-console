//! 跨进程 IPC 协议（docs/03 §1.4、§4，冻结）：
//! 本地 TCP 环回 + 4 字节大端长度前缀 + UTF-8 JSON `Envelope`；
//! 首帧 `hello{token,role}` 鉴权（token 错 E_AUTH / 版本不符 E_VERSION）；
//! 请求按 `id` 多路复用；事件广播（`evt`，id=0）；心跳 `ping/pong`；客户端可重连。
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, oneshot};

/// 协议版本（与 `hc_base::config::API_VERSION` 一致）。
pub const API_VERSION: u32 = 1;
/// 单帧上限 64 MB。
pub const MAX_FRAME: usize = 64 * 1024 * 1024;
/// 请求默认超时（协议错误码 E_TIMEOUT）。
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// 重连间隔（docs/03 §4.5：每 200 ms 重试，最多 10 s）。
pub const RECONNECT_INTERVAL: Duration = Duration::from_millis(200);
pub const RECONNECT_WAIT: Duration = Duration::from_secs(10);

/// 冻结错误码（docs/03 §4.4）。
pub mod codes {
    pub const E_AUTH: &str = "E_AUTH";
    pub const E_VERSION: &str = "E_VERSION";
    pub const E_BAD_FRAME: &str = "E_BAD_FRAME";
    pub const E_NOT_FOUND: &str = "E_NOT_FOUND";
    pub const E_INVALID: &str = "E_INVALID";
    pub const E_NOT_SUPPORTED: &str = "E_NOT_SUPPORTED";
    pub const E_CONFLICT: &str = "E_CONFLICT";
    pub const E_IO: &str = "E_IO";
    pub const E_INTERNAL: &str = "E_INTERNAL";
    pub const E_TIMEOUT: &str = "E_TIMEOUT";
    pub const E_DISCONNECTED: &str = "E_DISCONNECTED";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcError {
    pub code: String,
    pub message: String,
}

impl IpcError {
    pub fn new(code: &str, message: impl Into<String>) -> IpcError {
        IpcError {
            code: code.to_string(),
            message: message.into(),
        }
    }
    pub fn disconnected(msg: impl Into<String>) -> IpcError {
        IpcError::new(codes::E_DISCONNECTED, msg)
    }
    pub fn is(&self, code: &str) -> bool {
        self.code == code
    }
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for IpcError {}

pub type IpcResult<T> = std::result::Result<T, IpcError>;

/// 协议信封：`{v,id,kind,body}`（docs/03 §4.2）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Envelope {
    pub v: u32,
    pub id: u64,
    pub kind: String,
    pub body: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Request {
    pub cmd: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Response {
    pub ok: bool,
    #[serde(default)]
    pub result: Value,
    #[serde(default)]
    pub error: Option<IpcError>,
}

impl Response {
    pub fn ok(result: Value) -> Response {
        Response {
            ok: true,
            result,
            error: None,
        }
    }
    pub fn err(err: IpcError) -> Response {
        Response {
            ok: false,
            result: Value::Null,
            error: Some(err),
        }
    }
    pub fn err_code(code: &str, message: impl Into<String>) -> Response {
        Response::err(IpcError::new(code, message))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub name: String,
    pub payload: Value,
}

impl Event {
    pub fn new(name: impl Into<String>, payload: Value) -> Event {
        Event {
            name: name.into(),
            payload,
        }
    }
}

impl Envelope {
    pub fn new(id: u64, kind: &str, body: Value) -> Envelope {
        Envelope {
            v: API_VERSION,
            id,
            kind: kind.to_string(),
            body,
        }
    }
    pub fn req(id: u64, req: &Request) -> Envelope {
        Envelope::new(id, "req", serde_json::to_value(req).unwrap_or(Value::Null))
    }
    pub fn resp(id: u64, resp: &Response) -> Envelope {
        Envelope::new(
            id,
            "resp",
            serde_json::to_value(resp).unwrap_or(Value::Null),
        )
    }
    pub fn evt(evt: &Event) -> Envelope {
        Envelope::new(0, "evt", serde_json::to_value(evt).unwrap_or(Value::Null))
    }
    pub fn hello(token: &str, role: &str) -> Envelope {
        Envelope::new(
            0,
            "hello",
            serde_json::json!({ "token": token, "role": role }),
        )
    }
    pub fn ping() -> Envelope {
        Envelope::new(0, "ping", serde_json::json!({}))
    }
    pub fn pong() -> Envelope {
        Envelope::new(0, "pong", serde_json::json!({}))
    }
}

/// 编码一帧：`[4 字节大端长度 N][N 字节 UTF-8 JSON]`。
pub fn encode_frame(env: &Envelope) -> IpcResult<Vec<u8>> {
    let body = serde_json::to_vec(env)
        .map_err(|e| IpcError::new(codes::E_BAD_FRAME, format!("encode: {e}")))?;
    if body.len() > MAX_FRAME {
        return Err(IpcError::new(codes::E_BAD_FRAME, "frame too large"));
    }
    let mut buf = Vec::with_capacity(4 + body.len());
    buf.extend_from_slice(&(body.len() as u32).to_be_bytes());
    buf.extend_from_slice(&body);
    Ok(buf)
}

pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, env: &Envelope) -> IpcResult<()> {
    let buf = encode_frame(env)?;
    w.write_all(&buf)
        .await
        .map_err(|e| IpcError::disconnected(format!("write: {e}")))?;
    w.flush()
        .await
        .map_err(|e| IpcError::disconnected(format!("flush: {e}")))
}

/// 读一帧：`Ok(None)` = 对端正常关闭；坏帧/超长 → `E_BAD_FRAME`；中途断 → `E_DISCONNECTED`。
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> IpcResult<Option<Envelope>> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(IpcError::disconnected(format!("read len: {e}"))),
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(IpcError::new(
            codes::E_BAD_FRAME,
            format!("bad frame length {len}"),
        ));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)
        .await
        .map_err(|e| IpcError::disconnected(format!("read body: {e}")))?;
    let env: Envelope = serde_json::from_slice(&buf)
        .map_err(|e| IpcError::new(codes::E_BAD_FRAME, format!("bad json: {e}")))?;
    Ok(Some(env))
}

// ───────────────────────────── 服务端 ─────────────────────────────

type PeerMap = Arc<Mutex<HashMap<u64, mpsc::UnboundedSender<Envelope>>>>;

async fn reject_hello(wr: &mut OwnedWriteHalf, err: IpcError) -> IpcError {
    let env = Envelope::resp(0, &Response::err(err.clone()));
    let _ = write_frame(wr, &env).await;
    err
}

/// IPC 服务端：`bind` 监听 127.0.0.1:0；`accept` 完成 hello 鉴权；`broadcast` 向所有已连客户端推事件。
pub struct IpcServer {
    listener: TcpListener,
    addr: std::net::SocketAddr,
    token: String,
    peers: PeerMap,
    next_conn: AtomicU64,
}

impl IpcServer {
    /// 绑定 `127.0.0.1:0`（OS 给临时端口）。
    pub async fn bind(token: impl Into<String>) -> IpcResult<IpcServer> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| IpcError::new(codes::E_IO, format!("bind: {e}")))?;
        let addr = listener
            .local_addr()
            .map_err(|e| IpcError::new(codes::E_IO, format!("local_addr: {e}")))?;
        Ok(IpcServer {
            listener,
            addr,
            token: token.into(),
            peers: Arc::new(Mutex::new(HashMap::new())),
            next_conn: AtomicU64::new(1),
        })
    }

    pub fn local_addr(&self) -> std::net::SocketAddr {
        self.addr
    }

    /// 只 accept 一条 TCP 连接（取消安全：可放进 `tokio::select!` / `timeout` 与心跳定时器同跑，
    /// 不会在握手半途被取消而丢掉客户端）。
    pub async fn accept_tcp(&self) -> IpcResult<TcpStream> {
        let (stream, _peer) = self
            .listener
            .accept()
            .await
            .map_err(|e| IpcError::new(codes::E_IO, format!("accept: {e}")))?;
        let _ = stream.set_nodelay(true);
        Ok(stream)
    }

    /// 在已 accept 的 TCP 流上完成首帧 `hello` 鉴权（失败时回错误响应后断开）。
    pub async fn handshake(&self, stream: TcpStream) -> IpcResult<ServerConn> {
        let (mut rd, mut wr) = stream.into_split();

        let env = match read_frame(&mut rd).await {
            Ok(Some(e)) => e,
            Ok(None) => return Err(IpcError::disconnected("对端在 hello 前关闭")),
            Err(e) => return Err(reject_hello(&mut wr, e).await),
        };
        if env.v != API_VERSION {
            let err = IpcError::new(
                codes::E_VERSION,
                format!("api version {} != {API_VERSION}", env.v),
            );
            return Err(reject_hello(&mut wr, err).await);
        }
        if env.kind != "hello" {
            let err = IpcError::new(codes::E_AUTH, "first frame must be hello");
            return Err(reject_hello(&mut wr, err).await);
        }
        let role = env
            .body
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let token = env.body.get("token").and_then(Value::as_str).unwrap_or("");
        if token != self.token {
            let err = IpcError::new(codes::E_AUTH, "bad token");
            return Err(reject_hello(&mut wr, err).await);
        }
        // 鉴权通过：回一条 id=0 ok 响应，然后启动写任务
        write_frame(
            &mut wr,
            &Envelope::resp(
                0,
                &Response::ok(serde_json::json!({ "apiVersion": API_VERSION, "role": role })),
            ),
        )
        .await?;
        let (tx, mut rx) = mpsc::unbounded_channel::<Envelope>();
        tokio::spawn(async move {
            while let Some(env) = rx.recv().await {
                if write_frame(&mut wr, &env).await.is_err() {
                    break;
                }
            }
        });
        let conn_id = self.next_conn.fetch_add(1, Ordering::SeqCst);
        self.peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(conn_id, tx.clone());
        Ok(ServerConn {
            conn_id,
            role,
            rd,
            tx,
            peers: self.peers.clone(),
        })
    }

    /// 受理一条连接并完成首帧 `hello` 鉴权（失败时给对端回错误响应后断开）。需要可取消的 accept 时用
    /// `accept_tcp()` + `handshake(stream)` 两步。
    pub async fn accept(&self) -> IpcResult<ServerConn> {
        let stream = self.accept_tcp().await?;
        self.handshake(stream).await
    }

    /// 向所有已连接客户端广播事件（`evt`，id=0）。
    pub fn broadcast(&self, evt: &Event) {
        let env = Envelope::evt(evt);
        let peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        for tx in peers.values() {
            let _ = tx.send(env.clone());
        }
    }

    /// 当前在线连接数。
    pub fn peer_count(&self) -> usize {
        self.peers.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

/// 服务端连接上的一个请求：`responder.respond(...)` 按 id 回给客户端。
pub struct Incoming {
    pub id: u64,
    pub req: Request,
    pub responder: Responder,
}

/// 回包句柄（可在任意任务里用，发送即入该连接的写队列）。
#[derive(Clone)]
pub struct Responder {
    id: u64,
    tx: mpsc::UnboundedSender<Envelope>,
}

impl Responder {
    pub fn respond(self, resp: Response) {
        let _ = self.tx.send(Envelope::resp(self.id, &resp));
    }
    pub fn ok(self, result: Value) {
        self.respond(Response::ok(result));
    }
    pub fn err(self, err: IpcError) {
        self.respond(Response::err(err));
    }
}

/// 服务端已鉴权连接：`recv()` 取请求；`send_event()` 单播事件。
pub struct ServerConn {
    conn_id: u64,
    role: String,
    rd: OwnedReadHalf,
    tx: mpsc::UnboundedSender<Envelope>,
    peers: PeerMap,
}

impl fmt::Debug for ServerConn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerConn")
            .field("conn_id", &self.conn_id)
            .field("role", &self.role)
            .finish()
    }
}

impl ServerConn {
    pub fn role(&self) -> &str {
        &self.role
    }

    pub fn send_event(&self, evt: &Event) {
        let _ = self.tx.send(Envelope::evt(evt));
    }

    fn cleanup(&self) {
        self.peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.conn_id);
    }

    /// 收下一个请求；`ping` 自动回 `pong`；对端关闭返回 `Ok(None)`。
    pub async fn recv(&mut self) -> IpcResult<Option<Incoming>> {
        loop {
            match read_frame(&mut self.rd).await {
                Ok(None) => {
                    self.cleanup();
                    return Ok(None);
                }
                Err(e) => {
                    self.cleanup();
                    return Err(e);
                }
                Ok(Some(env)) => match env.kind.as_str() {
                    "req" => {
                        let req: Request = serde_json::from_value(env.body).map_err(|e| {
                            IpcError::new(codes::E_BAD_FRAME, format!("bad req: {e}"))
                        })?;
                        return Ok(Some(Incoming {
                            id: env.id,
                            req,
                            responder: Responder {
                                id: env.id,
                                tx: self.tx.clone(),
                            },
                        }));
                    }
                    "ping" => {
                        let _ = self.tx.send(Envelope::pong());
                    }
                    _ => {}
                },
            }
        }
    }
}

impl Drop for ServerConn {
    fn drop(&mut self) {
        self.cleanup();
    }
}

// ───────────────────────────── 客户端 ─────────────────────────────

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Response>>>>;
type EventCb = Arc<dyn Fn(Event) + Send + Sync>;
type DiscCb = Arc<dyn Fn() + Send + Sync>;

struct ClientShared {
    tx: mpsc::UnboundedSender<Envelope>,
    pending: PendingMap,
    events: broadcast::Sender<Event>,
    event_cbs: Mutex<Vec<EventCb>>,
    disc_cbs: Mutex<Vec<DiscCb>>,
    connected: AtomicBool,
    next_id: AtomicU64,
}

impl ClientShared {
    fn fail_all_pending(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        for (_, tx) in pending.drain() {
            let _ = tx.send(Response::err_code(codes::E_DISCONNECTED, "连接已断开"));
        }
    }
}

/// IPC 客户端：`connect` 建连鉴权 → 后台读写任务；`call` 并发多路复用；`subscribe/on_event` 收事件；断线回调 + 重连。
#[derive(Clone)]
pub struct IpcClient {
    shared: Arc<ClientShared>,
}

impl fmt::Debug for IpcClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IpcClient")
            .field("connected", &self.is_connected())
            .finish()
    }
}

impl IpcClient {
    /// 连接服务端并完成 hello 鉴权（token 错/版本不符返回对应错误码）。
    pub async fn connect(addr: &str, token: &str, role: &str) -> IpcResult<IpcClient> {
        let stream = TcpStream::connect(addr)
            .await
            .map_err(|e| IpcError::disconnected(format!("connect {addr}: {e}")))?;
        let _ = stream.set_nodelay(true);
        let (mut rd, mut wr) = stream.into_split();
        write_frame(&mut wr, &Envelope::hello(token, role)).await?;
        // 首帧应答（服务端对 hello 回 id=0 的 resp；若是事件帧则暂存稍后分发）
        let first = match tokio::time::timeout(Duration::from_secs(5), read_frame(&mut rd)).await {
            Ok(Ok(Some(e))) => e,
            Ok(Ok(None)) => return Err(IpcError::disconnected("服务端在鉴权前断开")),
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(IpcError::new(codes::E_TIMEOUT, "等待 hello 应答超时")),
        };
        let mut early_event: Option<Event> = None;
        match first.kind.as_str() {
            "resp" => {
                let resp: Response = serde_json::from_value(first.body)
                    .map_err(|e| IpcError::new(codes::E_BAD_FRAME, format!("hello resp: {e}")))?;
                if !resp.ok {
                    return Err(resp
                        .error
                        .unwrap_or_else(|| IpcError::new(codes::E_INTERNAL, "鉴权失败")));
                }
            }
            "evt" => {
                early_event = serde_json::from_value(first.body).ok();
            }
            other => {
                return Err(IpcError::new(
                    codes::E_BAD_FRAME,
                    format!("unexpected first frame kind {other}"),
                ))
            }
        }

        let (tx, mut rx) = mpsc::unbounded_channel::<Envelope>();
        let (ev_tx, _) = broadcast::channel::<Event>(256);
        let shared = Arc::new(ClientShared {
            tx: tx.clone(),
            pending: Arc::new(Mutex::new(HashMap::new())),
            events: ev_tx,
            event_cbs: Mutex::new(Vec::new()),
            disc_cbs: Mutex::new(Vec::new()),
            connected: AtomicBool::new(true),
            next_id: AtomicU64::new(1),
        });

        // 写任务
        tokio::spawn(async move {
            while let Some(env) = rx.recv().await {
                if write_frame(&mut wr, &env).await.is_err() {
                    break;
                }
            }
        });
        // 读任务
        {
            let shared = shared.clone();
            tokio::spawn(async move {
                loop {
                    match read_frame(&mut rd).await {
                        Ok(Some(env)) => match env.kind.as_str() {
                            "resp" => {
                                if let Ok(resp) = serde_json::from_value::<Response>(env.body) {
                                    if let Some(tx) = shared
                                        .pending
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .remove(&env.id)
                                    {
                                        let _ = tx.send(resp);
                                    }
                                }
                            }
                            "evt" => {
                                if let Ok(evt) = serde_json::from_value::<Event>(env.body) {
                                    let _ = shared.events.send(evt.clone());
                                    let cbs = shared
                                        .event_cbs
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .clone();
                                    for cb in cbs {
                                        cb(evt.clone());
                                    }
                                }
                            }
                            "ping" => {
                                let _ = shared.tx.send(Envelope::pong());
                            }
                            _ => {}
                        },
                        Ok(None) => break,
                        Err(_) => break,
                    }
                }
                shared.connected.store(false, Ordering::SeqCst);
                shared.fail_all_pending();
                let cbs = shared
                    .disc_cbs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                for cb in cbs {
                    cb();
                }
            });
        }

        let client = IpcClient { shared };
        if let Some(evt) = early_event {
            let _ = client.shared.events.send(evt.clone());
            let cbs = client
                .shared
                .event_cbs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            for cb in cbs {
                cb(evt.clone());
            }
        }
        Ok(client)
    }

    /// 带重连的建连（docs/03 §4.5：每 200 ms 重试，最多等 `wait`）。
    pub async fn connect_with_retry(
        addr: &str,
        token: &str,
        role: &str,
        wait: Duration,
    ) -> IpcResult<IpcClient> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            match IpcClient::connect(addr, token, role).await {
                Ok(c) => return Ok(c),
                Err(e) => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(e);
                    }
                }
            }
            tokio::time::sleep(RECONNECT_INTERVAL).await;
        }
    }

    /// 发一个请求并等响应（并发安全；按 id 多路复用）。
    pub async fn call(&self, cmd: &str, args: Value) -> IpcResult<Value> {
        if !self.is_connected() {
            return Err(IpcError::disconnected("未连接核心服务"));
        }
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel::<Response>();
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        let env = Envelope::req(
            id,
            &Request {
                cmd: cmd.to_string(),
                args,
            },
        );
        if self.shared.tx.send(env).is_err() {
            self.shared
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return Err(IpcError::disconnected("写队列已关闭"));
        }
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(resp)) => {
                if resp.ok {
                    Ok(resp.result)
                } else {
                    Err(resp
                        .error
                        .unwrap_or_else(|| IpcError::new(codes::E_INTERNAL, "未知错误")))
                }
            }
            Ok(Err(_)) => Err(IpcError::disconnected("连接在等待响应时断开")),
            Err(_) => {
                self.shared
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                Err(IpcError::new(codes::E_TIMEOUT, format!("{cmd} 超时")))
            }
        }
    }

    /// 订阅事件（tokio broadcast 通道）。
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.shared.events.subscribe()
    }

    /// 注册事件回调（每个事件都回调）。
    pub fn on_event(&self, f: impl Fn(Event) + Send + Sync + 'static) {
        self.shared
            .event_cbs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::new(f));
    }

    /// 注册断线回调。
    pub fn on_disconnect(&self, f: impl Fn() + Send + Sync + 'static) {
        self.shared
            .disc_cbs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::new(f));
    }

    pub fn is_connected(&self) -> bool {
        self.shared.connected.load(Ordering::SeqCst)
    }
}

// ───────────────────────────── 测试 ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "test-token-0123456789";

    #[test]
    fn frame_roundtrip_and_reject_bad_length() {
        let env = Envelope::req(
            7,
            &Request {
                cmd: "plan.addSong".into(),
                args: serde_json::json!({"name": "爱的誓言"}),
            },
        );
        let bytes = encode_frame(&env).unwrap();
        let n = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        assert_eq!(n, bytes.len() - 4);
        let back: Envelope = serde_json::from_slice(&bytes[4..]).unwrap();
        assert_eq!(env, back);
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            // 0 长度帧
            let mut cur = std::io::Cursor::new(vec![0u8, 0, 0, 0]);
            let e = read_frame(&mut cur).await.unwrap_err();
            assert_eq!(e.code, codes::E_BAD_FRAME);
            // 超过 64MB 的长度
            let mut cur = std::io::Cursor::new((MAX_FRAME as u32 + 1).to_be_bytes().to_vec());
            let e = read_frame(&mut cur).await.unwrap_err();
            assert_eq!(e.code, codes::E_BAD_FRAME);
        });
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn loopback_1000_out_of_order_responses_correct() {
        let server = IpcServer::bind(TOKEN).await.unwrap();
        let addr = server.local_addr().to_string();
        let token = TOKEN.to_string();
        // 服务端：把每个请求丢进独立任务，用不同延迟打乱回包顺序
        let srv = tokio::spawn(async move {
            let mut conn = server.accept().await.unwrap();
            assert_eq!(conn.role(), "console-ui");
            let mut answered = 0usize;
            while let Some(inc) = conn.recv().await.unwrap() {
                answered += 1;
                let id = inc.id;
                let n = inc.req.args.get("n").and_then(Value::as_i64).unwrap_or(0);
                assert_eq!(inc.req.cmd, "echo");
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(id % 7)).await;
                    inc.responder.ok(serde_json::json!(n * 2));
                });
                if answered == 1000 {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
            answered
        });

        let client = IpcClient::connect(&addr, &token, "console-ui")
            .await
            .unwrap();
        let mut set = tokio::task::JoinSet::new();
        for n in 0..1000i64 {
            let c = client.clone();
            set.spawn(async move {
                let r = c.call("echo", serde_json::json!({ "n": n })).await.unwrap();
                assert_eq!(r.as_i64(), Some(n * 2), "n={n} 的回包串了");
            });
        }
        while let Some(res) = set.join_next().await {
            res.unwrap();
        }
        let answered = srv.await.unwrap();
        assert_eq!(answered, 1000);
        assert!(client.is_connected());
    }

    #[tokio::test]
    async fn bad_token_rejected_with_e_auth() {
        let server = IpcServer::bind(TOKEN).await.unwrap();
        let addr = server.local_addr();
        let srv = tokio::spawn(async move {
            let r = server.accept().await;
            assert!(r.is_err());
            r.err().unwrap()
        });
        let mut s = TcpStream::connect(addr).await.unwrap();
        write_frame(&mut s, &Envelope::hello("wrong-token", "probe"))
            .await
            .unwrap();
        let resp = read_frame(&mut s).await.unwrap().unwrap();
        assert_eq!(resp.kind, "resp");
        let body: Response = serde_json::from_value(resp.body).unwrap();
        assert!(!body.ok);
        assert_eq!(body.error.unwrap().code, codes::E_AUTH);
        assert!(
            read_frame(&mut s).await.unwrap().is_none(),
            "鉴权失败后应断开"
        );
        let err = srv.await.unwrap();
        assert_eq!(err.code, codes::E_AUTH);
    }

    #[tokio::test]
    async fn wrong_version_rejected_with_e_version() {
        let server = IpcServer::bind(TOKEN).await.unwrap();
        let addr = server.local_addr();
        let srv = tokio::spawn(async move {
            let _ = server.accept().await;
        });
        let mut s = TcpStream::connect(addr).await.unwrap();
        let mut hello = Envelope::hello(TOKEN, "probe");
        hello.v = API_VERSION + 1;
        write_frame(&mut s, &hello).await.unwrap();
        let resp = read_frame(&mut s).await.unwrap().unwrap();
        let body: Response = serde_json::from_value(resp.body).unwrap();
        assert_eq!(body.error.unwrap().code, codes::E_VERSION);
        drop(s);
        srv.await.unwrap();
        // 客户端 connect 拿到同样的 E_VERSION
        let addr_s = addr.to_string();
        let srv2 = tokio::spawn(async move {
            let server = IpcServer::bind(TOKEN).await.unwrap();
            let a = server.local_addr().to_string();
            tokio::spawn(async move {
                let _ = server.accept().await;
            });
            a
        });
        let _ = addr_s;
        // 用真实 server 验证 connect 拿到 E_VERSION：直接改客户端不行，改用错误 token 验证 E_AUTH
        let a2 = srv2.await.unwrap();
        let bad = IpcClient::connect(&a2, "nope", "probe").await.unwrap_err();
        assert_eq!(bad.code, codes::E_AUTH);
    }

    #[tokio::test]
    async fn bad_first_frame_rejected() {
        let server = Arc::new(IpcServer::bind(TOKEN).await.unwrap());
        let addr = server.local_addr();
        // 第一帧不是 hello 而是 req
        let s1 = server.clone();
        let t1 = tokio::spawn(async move {
            let e = s1.accept().await.unwrap_err();
            assert_eq!(e.code, codes::E_AUTH);
        });
        let mut s = TcpStream::connect(addr).await.unwrap();
        write_frame(
            &mut s,
            &Envelope::req(
                1,
                &Request {
                    cmd: "x".into(),
                    args: Value::Null,
                },
            ),
        )
        .await
        .unwrap();
        let resp = read_frame(&mut s).await.unwrap().unwrap();
        let body: Response = serde_json::from_value(resp.body).unwrap();
        assert_eq!(body.error.unwrap().code, codes::E_AUTH);
        t1.await.unwrap();

        // 垃圾 JSON 帧
        let s2s = server.clone();
        let t2 = tokio::spawn(async move {
            let e = s2s.accept().await.unwrap_err();
            assert_eq!(e.code, codes::E_BAD_FRAME);
        });
        let mut s2 = TcpStream::connect(addr).await.unwrap();
        s2.write_all(&4u32.to_be_bytes()).await.unwrap();
        s2.write_all(b"{{{{").await.unwrap();
        let resp = read_frame(&mut s2).await.unwrap().unwrap();
        let body: Response = serde_json::from_value(resp.body).unwrap();
        assert_eq!(body.error.unwrap().code, codes::E_BAD_FRAME);
        t2.await.unwrap();
    }
    #[tokio::test]
    async fn events_broadcast_callbacks_and_ping_pong() {
        let server = Arc::new(IpcServer::bind(TOKEN).await.unwrap());
        let addr = server.local_addr().to_string();
        let srv_server = server.clone();
        let srv = tokio::spawn(async move {
            let mut c1 = srv_server.accept().await.unwrap();
            let _c2 = srv_server.accept().await.unwrap();
            tokio::time::sleep(Duration::from_millis(80)).await;
            let evt = Event::new(
                "PlanChanged",
                serde_json::json!({"revision": 5, "dirty": true, "itemCount": 19}),
            );
            srv_server.broadcast(&evt);
            let inc = c1.recv().await.unwrap().unwrap();
            inc.responder.ok(serde_json::json!({"items": 19}));
            tokio::time::sleep(Duration::from_millis(80)).await;
        });

        let c1 = IpcClient::connect(&addr, TOKEN, "console-ui")
            .await
            .unwrap();
        let c2 = IpcClient::connect(&addr, TOKEN, "display").await.unwrap();
        let mut r1 = c1.subscribe();
        let mut r2 = c2.subscribe();
        let got1 = tokio::time::timeout(Duration::from_secs(2), r1.recv())
            .await
            .unwrap()
            .unwrap();
        let got2 = tokio::time::timeout(Duration::from_secs(2), r2.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got1.name, "PlanChanged");
        assert_eq!(got1, got2);
        assert_eq!(got1.payload["revision"], 5);

        let hit = Arc::new(AtomicBool::new(false));
        let hit2 = hit.clone();
        c1.on_event(move |e| {
            if e.name == "PlanChanged" {
                hit2.store(true, Ordering::SeqCst);
            }
        });
        let res = c1
            .call("plan.summary", serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(res["items"], 19);
        srv.await.unwrap();

        // ping/pong：原始连接发 ping，服务端 conn.recv 自动回 pong，随后 close 得到 Ok(None)
        let server2 = IpcServer::bind(TOKEN).await.unwrap();
        let a2 = server2.local_addr();
        let srv2 = tokio::spawn(async move {
            let mut conn = server2.accept().await.unwrap();
            let r = conn.recv().await;
            assert!(matches!(r, Ok(None)));
        });
        let mut raw = TcpStream::connect(a2).await.unwrap();
        write_frame(&mut raw, &Envelope::hello(TOKEN, "probe"))
            .await
            .unwrap();
        let _ = read_frame(&mut raw).await.unwrap().unwrap();
        write_frame(&mut raw, &Envelope::ping()).await.unwrap();
        let pong = read_frame(&mut raw).await.unwrap().unwrap();
        assert_eq!(pong.kind, "pong");
        drop(raw);
        srv2.await.unwrap();
    }

    #[tokio::test]
    async fn disconnect_notifies_pending_call_and_callback() {
        let server = IpcServer::bind(TOKEN).await.unwrap();
        let addr = server.local_addr().to_string();
        let srv = tokio::spawn(async move {
            let mut conn = server.accept().await.unwrap();
            let _ = conn.recv().await; // 等第一条请求
            drop(conn); // 不回包直接断开
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
        let client = IpcClient::connect(&addr, TOKEN, "display").await.unwrap();
        let disc = Arc::new(AtomicBool::new(false));
        let d2 = disc.clone();
        client.on_disconnect(move || d2.store(true, Ordering::SeqCst));
        let r = client.call("never.answered", Value::Null).await;
        assert_eq!(r.unwrap_err().code, codes::E_DISCONNECTED);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!client.is_connected());
        assert!(disc.load(Ordering::SeqCst));
        assert_eq!(
            client.call("x", Value::Null).await.unwrap_err().code,
            codes::E_DISCONNECTED
        );
        srv.await.unwrap();
    }

    #[tokio::test]
    async fn connect_with_retry_waits_for_late_server() {
        // 固定端口，延迟 400ms 才开始监听并走握手 → 客户端每 200ms 重试直到连上
        let tmp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tmp.local_addr().unwrap();
        drop(tmp);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let l = TcpListener::bind(addr).await.unwrap();
            let (mut s, _) = l.accept().await.unwrap();
            let hello = read_frame(&mut s).await.unwrap().unwrap();
            assert_eq!(hello.kind, "hello");
            write_frame(
                &mut s,
                &Envelope::resp(0, &Response::ok(serde_json::json!({}))),
            )
            .await
            .unwrap();
            let req = read_frame(&mut s).await.unwrap().unwrap();
            assert_eq!(req.kind, "req");
            let body: Request = serde_json::from_value(req.body).unwrap();
            assert_eq!(body.cmd, "state");
            write_frame(
                &mut s,
                &Envelope::resp(req.id, &Response::ok(serde_json::json!({"ok": 1}))),
            )
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        });
        let c = IpcClient::connect_with_retry(
            &addr.to_string(),
            TOKEN,
            "console-ui",
            Duration::from_secs(3),
        )
        .await
        .unwrap();
        let v = c.call("state", Value::Null).await.unwrap();
        assert_eq!(v["ok"], 1);
    }
}
