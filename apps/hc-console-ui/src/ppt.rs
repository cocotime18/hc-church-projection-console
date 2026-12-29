//! PPT 放映代理（v1.1）：统一转发到同机 LAN 服务（`hc-service-svc`）的共享 PPT 宿主。
//!
//! 以前桌面控制台自己 spawn 一个 `tools/ppt_server.ps1`，手机端又 spawn 一个；两边各管各的 WPS，
//! 手机看不到桌面正在放映的 PPT，也就无法在放映中把手机翻页键优先切到 PPT。
//! 现在统一由 `hc-service-svc` 常驻唯一宿主（`/api/ppt/start|state|next|prev|end`）：
//! - 桌面 `ppt_displays / ppt_start / ppt_cmd` 仍从前端照旧调用，内部走本机 HTTP 调 LAN 服务；
//! - 手机 `/api/ppt/state` 与 `/api/ppt/next|prev` 看到的是同一份放映状态；
//! - 让位/恢复投影舞台（`ppt-hold`/`ppt-resume`）也由 LAN 服务统一负责（见 `crates/hc-service/src/lan.rs`）。
//!
//! 选屏：`hc_win::monitor::list_monitors()` + `ppt_target_for`（副屏带 COM 点坐标 + 物理像素，WPS 的 96dpi 换算同 6.3）。

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

fn lan_port() -> u16 {
    std::env::var("HC_LAN_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(9790)
}

/// LAN 服务令牌：取本机 `lan-token.json` 中具备 screen 能力的本机控制台角色（优先 full/admin/editor/pptPlay）。
fn lan_token() -> String {
    let Ok(p) = hc_base::paths::Paths::discover() else {
        return String::new();
    };
    let txt = std::fs::read_to_string(p.data_root.join("lan-token.json")).unwrap_or_default();
    let v: Value = serde_json::from_str(&txt).unwrap_or(Value::Null);
    for role in ["full", "admin", "editor", "pptPlay", "screenOnly"] {
        if let Some(t) = v
            .get("roles")
            .and_then(|r| r.get(role))
            .and_then(Value::as_str)
        {
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    String::new()
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// 解析 HTTP/1.1 响应体（兼容 Transfer-Encoding: chunked；axum 的 Json 响应也常是 content-length）。
fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let line = String::from_utf8_lossy(&data[..pos]);
        let hex = line.split(';').next().unwrap_or("").trim();
        let Ok(n) = usize::from_str_radix(hex, 16) else {
            break;
        };
        data = &data[pos + 2..];
        if n == 0 || data.len() < n {
            if n > 0 && data.len() < n {
                out.extend_from_slice(data);
            }
            break;
        }
        out.extend_from_slice(&data[..n]);
        data = &data[n..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

fn http_json(
    method: &str,
    path: &str,
    body: Option<&Value>,
    timeout_ms: u64,
) -> Result<Value, String> {
    let port = lan_port();
    let token = lan_token();
    let mut full_path = path.to_string();
    if !token.is_empty() {
        full_path.push(if full_path.contains('?') { '&' } else { '?' });
        full_path.push_str("token=");
        full_path.push_str(&url_encode(&token));
    }
    let body_str = body.map(|b| b.to_string()).unwrap_or_default();
    let req = format!(
        "{method} {full_path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body_str}",
        body_str.len()
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .map_err(|e| format!("连接局域网服务失败（PPT 需要控制台服务在线）：{e}"))?;
    let t = Duration::from_millis(timeout_ms);
    let _ = stream.set_read_timeout(Some(t));
    let _ = stream.set_write_timeout(Some(t));
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("发送 PPT 请求失败：{e}"))?;
    let _ = stream.flush();
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("读取 PPT 响应失败：{e}"))?;
    let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("PPT 服务无响应".into());
    };
    let head = String::from_utf8_lossy(&raw[..pos]).to_ascii_lowercase();
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut body_bytes = &raw[pos + 4..];
    let decoded;
    if head.contains("transfer-encoding: chunked") {
        decoded = decode_chunked(body_bytes);
        body_bytes = &decoded;
    }
    let v: Value = serde_json::from_slice(body_bytes)
        .map_err(|_| format!("PPT 服务返回异常（HTTP {status}）"))?;
    if status != 200 || v.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(v
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("PPT 操作失败")
            .to_string());
    }
    Ok(v)
}

async fn request(
    method: &'static str,
    path: &'static str,
    body: Option<Value>,
    timeout_ms: u64,
) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || http_json(method, path, body.as_ref(), timeout_ms))
        .await
        .map_err(|e| format!("PPT 请求线程失败：{e}"))?
}

fn with_ok(mut data: Value) -> Value {
    if let Value::Object(ref mut m) = data {
        m.insert("ok".into(), Value::Bool(true));
    }
    data
}

/// 显示器列表（6.3 `ppt:displays` 同形）：`[{index,label,primary,width,height}]`。
pub fn displays() -> Value {
    let ms = hc_win::monitor::list_monitors();
    Value::Array(
        ms.iter()
            .map(|m| {
                json!({
                    "index": m.index,
                    "label": m.label,
                    "primary": m.primary,
                    "width": m.width,
                    "height": m.height,
                })
            })
            .collect(),
    )
}

/// 把收件箱等处的相对路径（`inbox/files/x.pptx`）解析成存在的绝对路径；找不到返回 None。
fn resolve_ppt_path(path: &str) -> Option<String> {
    let p = Path::new(path);
    if p.is_file() {
        return Some(path.to_string());
    }
    if !p.is_absolute() {
        if let Ok(paths) = hc_base::paths::Paths::discover() {
            for base in [&paths.data_root, &paths.root] {
                let c = base.join(path);
                if c.is_file() {
                    return Some(c.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    None
}

/// 开始放映（6.3 `ppt:start`）：副屏时带 target（COM 点坐标 0.75 + physical 物理像素）。
pub async fn start(path: &str, display_index: Option<usize>) -> Result<Value, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("没有选择 PPT 文件".into());
    }
    let Some(path) = resolve_ppt_path(path) else {
        return Err(format!("PPT 文件不存在：{path}"));
    };
    let path = path.as_str();
    let ms = hc_win::monitor::list_monitors();
    let primary = ms.iter().find(|m| m.primary).cloned();
    let chosen = display_index.and_then(|i| ms.get(i).cloned()).or(primary);
    let target = chosen
        .as_ref()
        .and_then(hc_win::monitor::ppt_target_for)
        .unwrap_or(Value::Null);
    let args = json!({ "path": path, "target": target });
    let data = request("POST", "/api/ppt/start", Some(args), 125_000).await?;
    let state = data.get("state").cloned().unwrap_or(Value::Null);
    sync_hotkeys(&state);
    Ok(with_ok(state))
}

/// 放映控制（6.3 `ppt:cmd`）：只允许 state / next / prev / end / stop。
pub async fn cmd(name: &str) -> Result<Value, String> {
    let (method, path, body) = match name {
        "state" => ("GET", "/api/ppt/state", None),
        "next" => ("POST", "/api/ppt/next", Some(json!({}))),
        "prev" => ("POST", "/api/ppt/prev", Some(json!({}))),
        "end" | "stop" => ("POST", "/api/ppt/end", Some(json!({}))),
        _ => return Err("不支持的 PPT 操作".into()),
    };
    let data = request(method, path, body, 30_000).await?;
    let state = data.get("state").cloned().unwrap_or(Value::Null);
    sync_hotkeys(&state);
    Ok(with_ok(state))
}

// ---------- 全局翻页快捷键（6.3 ppt-block.js：globalShortcut.register('PageDown'/'PageUp')，放映中才注册） ----------
// 独立线程 RegisterHotKey + GetMessage 循环；线程退出即自动注销。WM_HOTKEY → cmd("next"/"prev") → 返回后按 playing 同步。
mod hotkeys {
    use super::*;
    use std::ffi::c_void;
    use std::sync::mpsc;

    const WM_QUIT: u32 = 0x0012;
    const WM_HOTKEY: u32 = 0x0312;
    const VK_PRIOR: u32 = 0x21; // PageUp
    const VK_NEXT: u32 = 0x22; // PageDown
    const ID_UP: i32 = 1;
    const ID_DOWN: i32 = 2;

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt_x: i32,
        pt_y: i32,
        l_private: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
        fn PostThreadMessageW(tid: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn GetCurrentThreadId() -> u32;
    }

    static THREAD: Mutex<Option<u32>> = Mutex::new(None);

    /// 放映中开启、结束后关闭；幂等。
    pub fn set(on: bool) {
        let Ok(mut g) = THREAD.lock() else { return };
        if on {
            if g.is_some() {
                return;
            }
            let (tx, rx) = mpsc::channel::<u32>();
            let spawned = std::thread::Builder::new()
                .name("hc-ppt-hotkeys".into())
                .spawn(move || unsafe {
                    let _ = RegisterHotKey(std::ptr::null_mut(), ID_DOWN, 0, VK_NEXT);
                    let _ = RegisterHotKey(std::ptr::null_mut(), ID_UP, 0, VK_PRIOR);
                    let _ = tx.send(GetCurrentThreadId());
                    let mut msg: Msg = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        if msg.message == WM_HOTKEY {
                            let c = match msg.w_param as i32 {
                                ID_DOWN => "next",
                                ID_UP => "prev",
                                _ => continue,
                            };
                            tauri::async_runtime::spawn(async move {
                                let _ = cmd(c).await;
                            });
                        }
                    }
                    let _ = UnregisterHotKey(std::ptr::null_mut(), ID_DOWN);
                    let _ = UnregisterHotKey(std::ptr::null_mut(), ID_UP);
                });
            if spawned.is_ok() {
                if let Ok(tid) = rx.recv_timeout(std::time::Duration::from_millis(800)) {
                    *g = Some(tid);
                }
            }
        } else if let Some(tid) = g.take() {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
    }
}

/// 每次拿到 PPT 状态后同步全局快捷键（放映中注册、结束注销）。
fn sync_hotkeys(data: &Value) {
    let playing = data
        .get("playing")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    hotkeys::set(playing);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_shape_has_expected_fields() {
        let d = displays();
        let arr = d.as_array().expect("显示器枚举必须是数组");
        assert!(!arr.is_empty(), "本机至少一块屏");
        let first = &arr[0];
        for k in ["index", "label", "primary", "width", "height"] {
            assert!(first.get(k).is_some(), "缺字段 {k}");
        }
    }

    #[tokio::test]
    async fn start_rejects_missing_file() {
        let e = start("", None).await.unwrap_err();
        assert!(e.contains("没有选择") || e.contains("不存在"));
        let e2 = start("D:/definitely/not/exist_ppt.pptx", None)
            .await
            .unwrap_err();
        assert!(e2.contains("不存在"));
    }

    #[tokio::test]
    async fn cmd_rejects_unknown_action() {
        assert!(cmd("format_disk").await.unwrap_err().contains("不支持"));
    }
}
