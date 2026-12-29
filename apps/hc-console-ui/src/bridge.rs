//! IPC 桥（W2，移植自 7.0 `crates/hc-console-ui/src/bridge.rs`，去掉 mpsc/egui，改为 Tauri 事件推送）：
//! 后台线程连 core（role `console-ui`）→ 首拉 state/sessions.list/tpl.list/display.snapshot → `core://push` emit；
//! 订阅 events（50ms 合并重拉 state+snapshot）；前端 `core_cmd` 的命令走同一条连接（`Bridge::request`）；
//! 断线发 `connected:false` 并自动重连（重读 runtime.json）。
//!
//! 推送形状：`core://push` = `{kind, data}`；kind ∈ state / sessions / templates / snapshot / toast / recovered / connected。

use crate::preview::PreviewService;
use hc_ipc::IpcClient;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

/// 需要重拉 state+snapshot 的事件（同 7.0 bridge.rs REFETCH_EVENTS）。
const REFETCH_EVENTS: &[&str] = &[
    "PlanChanged",
    "CursorChanged",
    "StageDoc",
    "DirtyChanged",
    "TemplatesChanged",
    "SettingsChanged",
    "SessionsChanged",
    "NoticeChanged",
    "Recovered",
    // B4：投影窗开关/尺寸/屏变化（用户点投影窗 X 关闭时 display-svc 回报 DisplayAck → core 广播
    // DisplayStatus）；不重拉 state 的话界面按钮还显示「投影开着」，下次点击发 close 而不是 open。
    "DisplayStatus",
];

/// 事件里哪些会真正改写 plan/settings，才需要重拉 `display.snapshot`；翻页/光标/投影开关只刷 state。
const SNAPSHOT_EVENTS: &[&str] = &["PlanChanged", "SettingsChanged", "Recovered"];

/// 哪些命令执行后需要检查 snapshot（导航/读状态/复制页面不改 plan，跳过省一次大包传输）。
fn needs_snapshot(name: &str) -> bool {
    !(name.starts_with("nav.")
        || name.starts_with("display.")
        || name.starts_with("video.")
        || name.starts_with("media.")
        || name.starts_with("materials.")
        || matches!(
            name,
            "page.copy"
                | "page.copyMany"
                | "page.state"
                | "state"
                | "sessions.list"
                | "tpl.list"
                | "style.get"
        ))
}

/// 快照指纹：只认 plan + settings。plan 没变就绝不重复推 snapshot（否则前端 planSeq 自增，
/// 全部页卡缩略图 URL 同时变化 → 整墙重拉/闪烁，还会把预览线程排满导致界面像卡死）。
fn snapshot_sig(snap: &Value) -> u64 {
    let mut h = DefaultHasher::new();
    // 2026-12-29：直接遍历 JSON 值算指纹，不再为 307 页 plan 每次 to_string() 生成一份 ~500KB 临时串。
    if let Some(v) = snap.get("plan") {
        1u8.hash(&mut h);
        crate::preview::hash_json_into(v, &mut h);
    } else {
        0u8.hash(&mut h);
    }
    if let Some(v) = snap.get("settings") {
        1u8.hash(&mut h);
        crate::preview::hash_json_into(v, &mut h);
    } else {
        0u8.hash(&mut h);
    }
    h.finish()
}

/// 快照一到就把节目单里所有本地视频源加进 asset 协议白名单（`allow_file`）。
/// 前端视频页用 plan 直接先起 `<video>`（不等 preview_meta，避免先闪一帧静态图）；
/// 若等 `preview_meta` 命令回来再 allow_file，`<video>` 的首个请求可能先到 → 403 → 误回落静态图。
/// 这里提前放行后二者就不再赛跑（绝对路径本身也够不着 allow_directory 的白名单）。
fn allow_snapshot_media(app: &AppHandle, snap: &Value) {
    let Some(items) = snap.pointer("/plan/items").and_then(Value::as_array) else {
        return;
    };
    let scope = app.asset_protocol_scope();
    let mut cands: Vec<&str> = Vec::new();
    for it in items {
        if let Some(s) = it.get("src").and_then(Value::as_str) {
            cands.push(s);
        }
        if let Some(s) = it.get("bg").and_then(Value::as_str) {
            cands.push(s);
        }
        if let Some(arr) = it.get("pageBgs").and_then(Value::as_array) {
            cands.extend(arr.iter().filter_map(Value::as_str));
        }
    }
    for s in cands {
        let s = s.trim();
        let low = s.to_ascii_lowercase();
        if s.is_empty() || low.starts_with("http://") || low.starts_with("https://") {
            continue;
        }
        if crate::preview::is_image_ext(s) {
            continue;
        }
        if let Some(p) = crate::preview::resolve_preview_video(s) {
            let _ = scope.allow_file(p);
        }
    }
}

async fn push_snapshot_if_changed(
    c: &IpcClient,
    app: &AppHandle,
    preview: &PreviewService,
    last_sig: &mut Option<u64>,
) {
    let Ok(snap) = c.call("display.snapshot", json!({})).await else {
        return;
    };
    let sig = snapshot_sig(&snap);
    if last_sig.map(|x| x == sig).unwrap_or(false) {
        return;
    }
    *last_sig = Some(sig);
    allow_snapshot_media(app, &snap);
    preview.set_snapshot(&snap);
    emit_push(app, "snapshot", snap);
}

struct CmdReq {
    name: String,
    args: Value,
    reply: oneshot::Sender<Result<Value, String>>,
}

/// 后台命令完成回执：由独立 task 发回桥事件循环，避免长命令（导出/导入）阻塞事件转发。
struct CmdDone {
    name: String,
    reply: oneshot::Sender<Result<Value, String>>,
    res: Result<Value, hc_ipc::IpcError>,
}

fn spawn_core_cmd(
    c: IpcClient,
    name: String,
    args: Value,
    reply: oneshot::Sender<Result<Value, String>>,
    done_tx: UnboundedSender<CmdDone>,
) {
    tokio::spawn(async move {
        let res = c.call(&name, args).await;
        let _ = done_tx.send(CmdDone { name, reply, res });
    });
}

/// UI 侧（Tauri 命令）持有的桥句柄：把命令发进桥线程并等回执。
#[derive(Clone)]
pub struct Bridge {
    cmd_tx: UnboundedSender<CmdReq>,
}

impl Bridge {
    /// 发一条 core 命令（走桥线程里同一条 IPC 连接）并等响应。
    pub async fn request(&self, name: &str, args: Value) -> Result<Value, String> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(CmdReq {
                name: name.to_string(),
                args,
                reply,
            })
            .map_err(|_| "IPC 桥线程已退出".to_string())?;
        rx.await.map_err(|_| "IPC 桥线程无响应".to_string())?
    }
}

/// core 当前是否有未保存修改：桥线程每次推 state 时顺手记下（关主窗时的未保存保护用）。
pub static CORE_DIRTY: AtomicBool = AtomicBool::new(false);

fn emit_push(app: &AppHandle, kind: &str, data: Value) {
    if kind == "state" {
        let dirty = data.get("dirty").and_then(Value::as_bool).or_else(|| {
            data.get("result")
                .and_then(|r| r.get("dirty"))
                .and_then(Value::as_bool)
        });
        if let Some(d) = dirty {
            CORE_DIRTY.store(d, Ordering::SeqCst);
        }
    }
    let _ = app.emit("core://push", json!({ "kind": kind, "data": data }));
}

/// 起后台 IPC 线程（守护式：进程退出即回收）。
/// `preview`：每拿到一份 `display.snapshot` 就喂给预览服务（W3：缩略图/预览/叠加层出图用当前计划）。
pub fn spawn(
    app: AppHandle,
    core: Option<String>,
    token: Option<String>,
    preview: PreviewService,
) -> Bridge {
    let (cmd_tx, cmd_rx) = unbounded_channel::<CmdReq>();
    let _ = std::thread::Builder::new()
        .name("hc-ui-ipc".into())
        .spawn(move || ipc_thread(app, cmd_rx, core, token, preview));
    Bridge { cmd_tx }
}

fn ipc_thread(
    app: AppHandle,
    mut cmd_rx: UnboundedReceiver<CmdReq>,
    core: Option<String>,
    token: Option<String>,
    preview: PreviewService,
) {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_) => return,
    };
    rt.block_on(async move {
        let mut first = true;
        loop {
            let is_first = first;
            first = false;
            let (addr, tok) = {
                let (c, t) = (core.clone(), token.clone());
                tokio::task::spawn_blocking(move || {
                    if is_first {
                        hc_base::runtime::resolve_target(c, t)
                    } else {
                        hc_base::runtime::resolve_reconnect_target(c, t)
                    }
                })
                .await
                .unwrap_or_default()
            };
            if addr.is_empty() {
                tokio::time::sleep(Duration::from_millis(300)).await;
                continue;
            }
            let wait = if is_first {
                Duration::from_secs(10)
            } else {
                Duration::from_millis(800)
            };
            let c = match IpcClient::connect_with_retry(&addr, &tok, "console-ui", wait).await {
                Ok(c) => c,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    continue;
                }
            };
            let mut evs = c.subscribe();
            hc_base::info!("已连接 core {addr}");

            // 首拉：state / sessions.list / tpl.list / display.snapshot
            if let Ok(raw) = c.call("state", json!({})).await {
                emit_push(&app, "state", raw);
                emit_push(&app, "connected", json!(true));
            }
            if let Ok(v) = c.call("sessions.list", json!({})).await {
                emit_push(&app, "sessions", v);
            }
            if let Ok(v) = c.call("tpl.list", json!({})).await {
                emit_push(&app, "templates", v);
            }
            let mut last_snap_sig: Option<u64> = None;
            push_snapshot_if_changed(&c, &app, &preview, &mut last_snap_sig).await;

            let mut tick = tokio::time::interval(Duration::from_millis(300));
            let mut refetch = tokio::time::interval(Duration::from_millis(50));
            refetch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut pending_refetch = false;
            let mut pending_snap = false;
            let (done_tx, mut done_rx) = unbounded_channel::<CmdDone>();
            let mut cmd_inflight = false;

            loop {
                tokio::select! {
                    ev = evs.recv() => match ev {
                        Ok(ev) => {
                            if ev.name == "Recovered" {
                                let from_disk = ev.payload.get("from_disk").and_then(Value::as_bool).unwrap_or(true);
                                hc_base::info!("core 已重启恢复（Recovered from_disk={from_disk}）");
                                emit_push(&app, "recovered", json!({ "from_disk": from_disk }));
                            }
                            if ev.name == "SessionsChanged" {
                                if let Ok(v) = c.call("sessions.list", json!({})).await {
                                    emit_push(&app, "sessions", v);
                                }
                            }
                            if ev.name == "TemplatesChanged" {
                                if let Ok(v) = c.call("tpl.list", json!({})).await {
                                    emit_push(&app, "templates", v);
                                }
                            }
                            if ev.name == "Toast" {
                                let text = ev.payload.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                                let level = ev.payload.get("level").and_then(Value::as_str).unwrap_or("info").to_string();
                                emit_push(&app, "toast", json!({ "text": text, "level": level }));
                            }
                            // W9b-2（A1）：节目媒体状态（display-svc 上报）→ 界面媒体播放条（轻推，不触发 state/snapshot 重拉）
                            if ev.name == "VideoState" {
                                emit_push(&app, "video", ev.payload.clone());
                            }
                            // T01：素材扫描/缩略图后台进度（轻推，不触发 state 重拉）
                            if ev.name == "MaterialsStatus" {
                                emit_push(&app, "materials", ev.payload.clone());
                            }
                            // P2-2：导入/导出进度（轻推，不触发 state/snapshot 重拉）
                            if ev.name == "TransferProgress" {
                                emit_push(&app, "transfer", ev.payload.clone());
                            }
                            if REFETCH_EVENTS.contains(&ev.name.as_str()) {
                                // 50ms tick 合并：一次编辑 4 个事件只拉 1 次 state；只有 PlanChanged/SettingsChanged
                                // 等真正改快照的事件才重拉 snapshot，避免翻页光标触发整墙重绘。
                                pending_refetch = true;
                                if SNAPSHOT_EVENTS.contains(&ev.name.as_str()) {
                                    pending_snap = true;
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            pending_refetch = true;
                            pending_snap = true;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    },
                    _ = refetch.tick() => {
                        if pending_refetch {
                            pending_refetch = false;
                            if let Ok(raw) = c.call("state", json!({})).await {
                                emit_push(&app, "state", raw);
                            }
                        }
                        if pending_snap {
                            pending_snap = false;
                            push_snapshot_if_changed(&c, &app, &preview, &mut last_snap_sig).await;
                        }
                    },
                    // 前端命令：在独立 task 里 call，事件循环继续转发进度事件；完成后回执并推最新 state/snapshot
                    Some(req) = cmd_rx.recv(), if !cmd_inflight => {
                        let CmdReq { name, args, reply } = req;
                        cmd_inflight = true;
                        spawn_core_cmd(c.clone(), name, args, reply, done_tx.clone());
                    }
                    Some(done) = done_rx.recv() => {
                        cmd_inflight = false;
                        let CmdDone { name, reply, res } = done;
                        match res {
                            Ok(resp) => {
                                if let Some(st) = resp.get("state") {
                                    emit_push(&app, "state", st.clone());
                                } else if name == "sessions.list" {
                                    emit_push(&app, "sessions", resp.clone());
                                } else if name == "tpl.list" {
                                    emit_push(&app, "templates", resp.clone());
                                }
                                let _ = reply.send(Ok(resp));
                                if let Ok(st) = c.call("state", json!({})).await {
                                    emit_push(&app, "state", st);
                                }
                                if name.starts_with("session.") {
                                    if let Ok(v) = c.call("sessions.list", json!({})).await {
                                        emit_push(&app, "sessions", v);
                                    }
                                }
                                if name.starts_with("tpl.") {
                                    if let Ok(v) = c.call("tpl.list", json!({})).await {
                                        emit_push(&app, "templates", v);
                                    }
                                }
                                if needs_snapshot(&name) {
                                    push_snapshot_if_changed(&c, &app, &preview, &mut last_snap_sig).await;
                                }
                            }
                            Err(e) => {
                                let text = format!("命令失败（{name}）：{e}");
                                emit_push(&app, "toast", json!({ "text": text, "level": "error" }));
                                let _ = reply.send(Err(e.to_string()));
                            }
                        }
                    }
                    _ = tick.tick() => {
                        if !c.is_connected() {
                            break;
                        }
                    }
                }
            }
            // 断线：通知前端，稍后重连（重读 runtime.json：core 重启会换端口/token）
            hc_base::warn!("core 连接断开，准备重连（重读 runtime.json）");
            emit_push(&app, "connected", json!(false));
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_and_page_copy_skip_snapshot_but_edits_need_it() {
        assert!(!needs_snapshot("nav.goto"));
        assert!(!needs_snapshot("nav.pageNext"));
        assert!(!needs_snapshot("page.copy"));
        assert!(!needs_snapshot("display.open"));
        assert!(!needs_snapshot("video.cmd"));
        assert!(needs_snapshot("page.paste"));
        assert!(needs_snapshot("page.cut"));
        assert!(needs_snapshot("page.setText"));
        assert!(needs_snapshot("item.addText"));
        assert!(needs_snapshot("settings.set"));
    }

    #[test]
    fn snapshot_sig_changes_only_when_plan_or_settings_change() {
        let a =
            json!({"plan": {"items": [{"name": "A"}]}, "settings": {"scale": 1}, "itemIndex": 0});
        let nav_only =
            json!({"plan": {"items": [{"name": "A"}]}, "settings": {"scale": 1}, "itemIndex": 1});
        let edit =
            json!({"plan": {"items": [{"name": "B"}]}, "settings": {"scale": 1}, "itemIndex": 0});
        assert_eq!(snapshot_sig(&a), snapshot_sig(&nav_only));
        assert_ne!(snapshot_sig(&a), snapshot_sig(&edit));
    }

    /// P2-2 回归：长命令在独立 task 执行时，事件循环仍能立即收到 TransferProgress，
    /// 不会被命令的 c.call 阻塞（否则前端只能看到 2% 然后直接 100%）。
    #[tokio::test]
    async fn spawn_core_cmd_does_not_block_events_while_pending() {
        use hc_ipc::{Event, IpcServer};
        let srv = std::sync::Arc::new(IpcServer::bind("test-token").await.unwrap());
        let addr = srv.local_addr().to_string();
        let srv2 = srv.clone();
        tokio::spawn(async move {
            let mut conn = srv2.accept().await.unwrap();
            if let Ok(Some(inc)) = conn.recv().await {
                let srv3 = srv2.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    srv3.broadcast(&Event::new(
                        "TransferProgress",
                        json!({"dir": "export", "pct": 42, "msg": "正在打包素材 1/2"}),
                    ));
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    inc.responder.ok(json!({"ok": true}));
                });
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(conn);
        });

        let c = IpcClient::connect(&addr, "test-token", "console-ui-test")
            .await
            .unwrap();
        let mut evs = c.subscribe();
        let (reply_tx, mut reply_rx) = oneshot::channel();
        let (done_tx, mut done_rx) = unbounded_channel();
        spawn_core_cmd(c.clone(), "slow".into(), json!({}), reply_tx, done_tx);

        let ev = tokio::time::timeout(Duration::from_millis(500), evs.recv())
            .await
            .expect("事件超时")
            .unwrap();
        assert_eq!(ev.name, "TransferProgress");
        assert_eq!(ev.payload["pct"], 42);
        assert!(reply_rx.try_recv().is_err(), "命令应仍在执行中");

        let done = tokio::time::timeout(Duration::from_millis(500), done_rx.recv())
            .await
            .expect("done 超时")
            .unwrap();
        assert_eq!(done.name, "slow");
        let resp = done.res.expect("命令应成功");
        assert_eq!(resp["ok"], true);
        done.reply.send(Ok(resp)).unwrap();
        let resp = reply_rx.await.unwrap().unwrap();
        assert_eq!(resp["ok"], true);
    }
}
