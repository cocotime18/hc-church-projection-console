//! 本地可编程接口（P8-1 第一刀）：`127.0.0.1:7780` 的 `/api/call`、`/api/help`、`/api/state`、`/api/ping`。
//!
//! 对照旧版 `main.js` 3145–3295 行 `apiHandler`：
//! - 只给本机脚本用：`sec-fetch-site: cross-site` 直接 403；POST 必须 `content-type: application/json`（否则 415）；
//! - 响应统一 JSON + `cache-control: no-store`；
//! - 信封：成功 `{ok:true,data}`，失败 `{ok:false,error[,code]}`；`/api/call` 追加 `{ms, fn}`；`/`、`/api/ping` 追加 `{port,pid,dataDir,help:"/api/help"}`；
//! - **不直接改状态**：除 `ping`/`help` 本地回，其余 `fn` 一律 `IpcClient.call(fn, args)` 转给 core（见 docs/03 §3 命令名）。
//! - 启动写 `data/api.json{port,host,pid,url,help,at}`（多实例/顺延端口只写 `data/api-<port>.json` 的细节后续刀补）。

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use hc_ipc::IpcClient;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;
use tokio::sync::RwLock;

/// 本地 API 监听地址（只绑环回）。
pub const API_HOST: &str = "127.0.0.1";
/// 旧版端口（`config/ports.js` 的 api）。
pub const API_PORT: u16 = 7790;
/// 请求体上限（旧版 4e6 字节）。
pub const API_BODY_MAX: usize = 4_000_000;

/// 与 core 的共享连接：service 的 `core_event_loop` 连上后放进来、断线清空；API 每次调用取克隆发 Req。
pub type CoreLink = Arc<RwLock<Option<IpcClient>>>;

/// 本地 API 运行时上下文。
#[derive(Clone)]
pub struct ApiCtx {
    pub data_dir: PathBuf,
    pub port: u16,
    pub core: CoreLink,
}

/// 旧版 83 个 API 函数名（`tools/contract-baseline.json` 基线，顺序一致）。
pub const API_FUNCTION_NAMES: [&str; 83] = [
    "plan.list",
    "plan.get",
    "item.free",
    "item.freeOff",
    "item.freeEdit",
    "lib.items",
    "lib.apply",
    "page.state",
    "page.goto",
    "page.next",
    "page.prev",
    "page.list",
    "page.bg",
    "page.add",
    "plan.addSong",
    "plan.addBible",
    "plan.addText",
    "plan.rename",
    "plan.setText",
    "plan.del",
    "plan.move",
    "sec.move",
    "plan.splice",
    "plan.clear",
    "plan.newService",
    "style.get",
    "style.set",
    "style.reset",
    "item.tpl",
    "item.bg",
    "tags.list",
    "tags.add",
    "tags.rename",
    "tags.del",
    "item.use",
    "plan.useFilter",
    "tpl.use",
    "tpl.list",
    "tpl.save",
    "tpl.default",
    "tpl.delete",
    "tpl.rename",
    "tpl.copy",
    "ui.show",
    "ui.probe",
    "tpl.applyAll",
    "settings.get",
    "settings.set",
    "save.now",
    "display.open",
    "display.close",
    "songs.search",
    "songs.tree",
    "songs.get",
    "songs.add",
    "mylib.reload",
    "plan.revision",
    "songs.setLyrics",
    "songs.lib.create",
    "songs.lib.delete",
    "session.list",
    "session.current",
    "session.open",
    "session.new",
    "session.rename",
    "session.save",
    "session.del",
    "session.delMany",
    "session.importPC",
    "session.importPect",
    "home.show",
    "home.hide",
    "home.manage",
    "dom.css",
    "dom.js",
    "dom.probe",
    "bible.versions",
    "bible.books",
    "bible.chapter",
    "bible.search",
    "bible.version",
    "notice.set",
    "notice.get",
];

/// 旧版 `API_HELP` 形状：`{version, transport, locate, commands:[[fn, args, desc], ...]}`（83 行，名字/顺序与基线一致）。
pub fn api_help() -> Value {
    let cmds: Vec<[&str; 3]> = vec![
        [
            "plan.list",
            "{withStyle?}",
            "节目清单（类型/名称/页数/模板/背景）",
        ],
        ["plan.get", "{i?}", "某一项的完整数据（默认当前项）"],
        [
            "item.free",
            "{blocks:[…]}",
            "把当前项改成自由布局（x/y/w/fs 百分比）",
        ],
        ["item.freeOff", "{}", "当前项退回「一行一页」普通文本"],
        ["item.freeEdit", "{on?}", "开关自由排版编辑"],
        [
            "lib.items",
            "{tag?, kind?, kw?, limit?}",
            "素材库清单（题材/视频·图片/关键词）",
        ],
        ["lib.apply", "{file}", "把素材库某个文件设为当前项背景"],
        ["page.state", "{}", "当前投影页状态"],
        [
            "page.goto",
            "{i?, page?}",
            "跳节目 / 跳页（歌曲 page0=歌名页）",
        ],
        ["page.next", "{}", "下一页"],
        ["page.prev", "{}", "上一页"],
        ["page.list", "{}", "当前项页面清单"],
        ["page.bg", "{page?, path}", "设某页背景"],
        ["page.add", "{i?, …}", "加一页"],
        ["plan.addSong", "{name, sections?}", "按歌名加歌"],
        [
            "plan.addBible",
            "{ref}",
            "按经文引用加经文：约3:16 / 创1:1-3 / 诗23（整章）",
        ],
        ["plan.addText", "{name, lines:[]}", "加一条文本（每行一页）"],
        ["plan.rename", "{i?, name}", "改节目名"],
        ["plan.setText", "{i?, sections?|lines?}", "改歌词/文本正文"],
        ["plan.del", "{i}", "删除一项"],
        ["plan.move", "{from, to}", "移动顺序"],
        ["sec.move", "{from, to, i?}", "重排段落页号"],
        [
            "plan.splice",
            "{song, i?, at?}",
            "跨歌拼接：把歌库那首歌的段落接进当前节目",
        ],
        ["plan.clear", "{}", "清空节目单"],
        [
            "plan.newService",
            "{name, songs:[], verses:[], text:[], openText:[], countdown}",
            "一键排整场（原子）",
        ],
        ["style.get", "{target?}", "取标题或主体样式"],
        [
            "style.set",
            "{target?, patch}",
            "改样式：scale/color/font/posY/align/lineHeight/shadow/bgAlpha/dim/titleOn…",
        ],
        ["style.reset", "{target?}", "把标题或主体样式恢复默认"],
        [
            "item.tpl",
            "{name, i?}",
            "给当前节目套模板（标题+主体+背景）",
        ],
        ["item.bg", "{path, i?}", "换背景（相对文件名或绝对路径）"],
        [
            "tags.list",
            "{}",
            "用途清单 + 每个用途挂了几项 + 没挂的项数",
        ],
        ["tags.add", "{name}", "新增用途"],
        ["tags.rename", "{from, to}", "改用途（同步已挂节目与模板）"],
        ["tags.del", "{name}", "删用途"],
        [
            "item.use",
            "{i?, use}",
            "给某个节目挂用途（省略 i = 当前项；use 空 = 摘掉）",
        ],
        ["plan.useFilter", "{use}", "按用途看节目（只影响界面突出）"],
        ["tpl.use", "{name?, use}", "给模板挂用途"],
        ["tpl.list", "{kind?}", "模板清单（song / bible）"],
        ["tpl.save", "{name?}", "把当前节目的标题+主体存成模板"],
        ["tpl.default", "{name}", "设为该类默认模板"],
        ["tpl.delete", "{name, kind?}", "删模板"],
        ["tpl.rename", "{from, to}", "模板改名"],
        ["tpl.copy", "{from, to}", "复制模板"],
        ["ui.show", "{}", "调试类函数不迁移（E_NOT_SUPPORTED）"],
        ["ui.probe", "{}", "调试类函数不迁移（E_NOT_SUPPORTED）"],
        ["tpl.applyAll", "{kind}", "把该类默认模板套到所有同类节目"],
        ["settings.get", "{}", "读软件默认设置"],
        ["settings.set", "{patch}", "改软件默认设置"],
        ["save.now", "{}", "立即保存节目单"],
        ["display.open", "{monitor?}", "开投影"],
        ["display.close", "{}", "关投影"],
        [
            "songs.search",
            "{kw, withLyric?, byName?, limit?, big?}",
            "搜歌：本地库 + 大歌库",
        ],
        ["songs.tree", "{}", "歌库树与数量"],
        ["songs.get", "{name}", "取一首歌的全部段落"],
        ["songs.add", "{name, lib?, sections?}", "往我的歌库加歌"],
        ["mylib.reload", "{}", "重载我的歌库"],
        [
            "plan.revision",
            "{}",
            "节目单修订摘要（dirty/items/name/file）",
        ],
        [
            "songs.setLyrics",
            "{name|id, sections}",
            "改我的歌库里的歌词，节目单同名项同步",
        ],
        ["songs.lib.create", "{name}", "建歌库"],
        ["songs.lib.delete", "{name}", "删歌库（歌回默认歌库）"],
        ["session.list", "{}", "场次清单：id / 名字 / 时间 / 节目数"],
        ["session.current", "{}", "当前场次"],
        ["session.open", "{id}", "打开场次"],
        ["session.new", "{name}", "新建场次"],
        ["session.rename", "{id, name}", "场次改名"],
        ["session.save", "{}", "保存当前场次"],
        ["session.del", "{ids}", "删场次"],
        ["session.delMany", "{ids}", "批量删场次"],
        ["session.importPC", "{…}", "导入 .pc 场次包"],
        ["session.importPect", "{…}", "导入 .pect 场次包"],
        ["home.show", "{}", "界面：回首页"],
        ["home.hide", "{}", "界面：离开首页"],
        ["home.manage", "{}", "界面：场次管理"],
        ["dom.css", "{}", "调试类函数不迁移（E_NOT_SUPPORTED）"],
        ["dom.js", "{}", "调试类函数不迁移（E_NOT_SUPPORTED）"],
        ["dom.probe", "{}", "调试类函数不迁移（E_NOT_SUPPORTED）"],
        ["bible.versions", "{}", "经文库清单与当前版本"],
        ["bible.books", "{testament?}", "书卷表（ot / nt / all）"],
        ["bible.chapter", "{book, ch}", "整章经文"],
        ["bible.search", "{ref?|kw?, limit?}", "按引用或关键词搜经文"],
        [
            "bible.version",
            "{key}",
            "切经文库（CUVS/CUVT/CNV/CCBS/KJV/NIV）",
        ],
        ["notice.set", "{text, secs?}", "发底栏通知（30 秒过期）"],
        ["notice.get", "{}", "读当前通知（notice/on）"],
    ];
    debug_assert_eq!(cmds.len(), API_FUNCTION_NAMES.len());
    json!({
        "version": hc_base::config::API_VERSION,
        "transport": "本机 HTTP，127.0.0.1（端口见 data/api.json）。POST /api/call {\"fn\":\"命令\",\"args\":{...}}，也可 GET /api/call?fn=..&args={}",
        "locate": "定位全部是软件语义：节目下标 i / 页 page / 样式目标 title|body / 模板名 / 歌库名 / 经文引用。不需要截图与坐标。",
        "commands": cmds,
        "names": API_FUNCTION_NAMES.to_vec(),
        "note": "P8-1 第二刀：/api/help 列齐旧 83 函数名；/api/call 透传 core —— 已对位：state/plan.list/plan.get/plan.revision/plan.addText/plan.addSong/plan.addBible/plan.rename/plan.del/plan.move/plan.clear/plan.newService/plan.splice/sec.move/page.goto/page.next/page.prev/page.add/item.tpl/item.bg/style.get/style.set/style.reset/tpl.list/tpl.save/tpl.delete/tpl.rename/tpl.copy/tpl.default/tpl.applyAll/combo.*/songs.search/songs.add/songs.list/bible.books/bible.chapter/bible.search/bible.resolve/session.list/session.new/session.open/session.rename/session.save/session.del/notice.set/notice.clear/notice.get/display.open/display.close/display.snapshot/save.now/settings.get/media.*/bgs.list/fonts.list；调试类 ui.show/ui.probe/dom.css/dom.js/dom.probe 固定 E_NOT_SUPPORTED；其余旧名回 E_NOT_SUPPORTED「尚未迁移」，逐项对位与金样本后续刀补",
    })
}
fn send_json(code: StatusCode, v: &Value) -> Response {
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

fn err_msg(msg: impl Into<String>) -> Value {
    json!({"ok": false, "error": msg.into()})
}

fn cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().eq_ignore_ascii_case("cross-site"))
        .unwrap_or(false)
}

fn json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase().contains("application/json"))
        .unwrap_or(false)
}

/// `data/plan.json` 的项数（只读，给 `ping` 的 `items` 用；读不到按 0）。
fn plan_item_count(data_dir: &Path) -> usize {
    std::fs::read(data_dir.join("plan.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("items").and_then(Value::as_array).map(|a| a.len()))
        .unwrap_or(0)
}

/// 执行一个 API 函数：`ping` / `help` 本地回，其余转 core。
async fn exec(ctx: &ApiCtx, fn_name: &str, args: Value) -> Value {
    match fn_name {
        "ping" => json!({
            "ok": true,
            "data": {
                "app": "pc-console",
                "api": hc_base::config::API_VERSION,
                "items": plan_item_count(&ctx.data_dir),
            }
        }),
        "help" => json!({"ok": true, "data": api_help()}),
        "" => err_msg("缺少 fn（POST /api/call {\"fn\":\"state\",\"args\":{}}）"),
        other => {
            let cli = ctx.core.read().await.clone();
            let Some(cli) = cli else {
                return err_msg("未连上 core（本地 API 只转发 core 命令）");
            };
            match cli.call(other, args).await {
                Ok(v) => json!({"ok": true, "data": v}),
                Err(e) => json!({"ok": false, "error": e.message, "code": e.code}),
            }
        }
    }
}

async fn handle_ping(State(ctx): State<ApiCtx>, headers: HeaderMap) -> Response {
    if cross_site(&headers) {
        return send_json(StatusCode::FORBIDDEN, &err_msg("cross-site 请求被拒绝"));
    }
    let r = exec(&ctx, "ping", json!({})).await;
    let mut v = json!({
        "port": ctx.port,
        "pid": std::process::id(),
        "dataDir": ctx.data_dir.display().to_string(),
        "help": "/api/help",
    });
    if let (Some(m), Some(r)) = (v.as_object_mut(), r.as_object()) {
        for (k, val) in r {
            m.insert(k.clone(), val.clone());
        }
    }
    send_json(StatusCode::OK, &v)
}

async fn handle_help(State(ctx): State<ApiCtx>, headers: HeaderMap) -> Response {
    if cross_site(&headers) {
        return send_json(StatusCode::FORBIDDEN, &err_msg("cross-site 请求被拒绝"));
    }
    let r = exec(&ctx, "help", json!({})).await;
    send_json(StatusCode::OK, &r)
}

async fn handle_state(State(ctx): State<ApiCtx>, headers: HeaderMap) -> Response {
    if cross_site(&headers) {
        return send_json(StatusCode::FORBIDDEN, &err_msg("cross-site 请求被拒绝"));
    }
    let r = exec(&ctx, "state", json!({})).await;
    send_json(StatusCode::OK, &r)
}

async fn handle_call_get(
    State(ctx): State<ApiCtx>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if cross_site(&headers) {
        return send_json(StatusCode::FORBIDDEN, &err_msg("cross-site 请求被拒绝"));
    }
    let args: Value = match q.get("args") {
        Some(s) if !s.trim().is_empty() => match serde_json::from_str::<Value>(s) {
            Ok(v) => v,
            Err(_) => return send_json(StatusCode::BAD_REQUEST, &err_msg("args 不是合法 JSON")),
        },
        _ => json!({}),
    };
    let fn_name = q.get("fn").map(String::as_str).unwrap_or("");
    let t0 = Instant::now();
    let r = exec(&ctx, fn_name, args).await;
    let mut out = json!({"ms": t0.elapsed().as_millis() as i64});
    if let (Some(m), Some(ro)) = (out.as_object_mut(), r.as_object()) {
        for (k, v) in ro {
            m.insert(k.clone(), v.clone());
        }
    }
    send_json(StatusCode::OK, &out)
}

async fn handle_call_post(
    State(ctx): State<ApiCtx>,
    headers: HeaderMap,
    method: Method,
    body: Bytes,
) -> Response {
    if cross_site(&headers) {
        return send_json(StatusCode::FORBIDDEN, &err_msg("cross-site 请求被拒绝"));
    }
    if method == Method::POST && !json_content_type(&headers) {
        return send_json(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            &err_msg("POST 必须带 content-type: application/json"),
        );
    }
    if body.len() > API_BODY_MAX {
        return send_json(
            StatusCode::PAYLOAD_TOO_LARGE,
            &err_msg("body 超过 4MB 上限"),
        );
    }
    let text = String::from_utf8_lossy(&body);
    let b: Value = if text.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.is_object() => v,
            _ => return send_json(StatusCode::BAD_REQUEST, &err_msg("body 不是合法 JSON")),
        }
    };
    let fn_name = match b.get("fn") {
        Some(Value::String(s)) => s.clone(),
        Some(v) if !v.is_null() => v.to_string(),
        _ => String::new(),
    };
    let args = b
        .get("args")
        .filter(|v| !v.is_null())
        .or_else(|| b.get("params"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let t0 = Instant::now();
    let r = exec(&ctx, &fn_name, args).await;
    let mut out = json!({"ms": t0.elapsed().as_millis() as i64, "fn": fn_name});
    if let (Some(m), Some(ro)) = (out.as_object_mut(), r.as_object()) {
        for (k, v) in ro {
            m.insert(k.clone(), v.clone());
        }
    }
    send_json(StatusCode::OK, &out)
}

async fn handle_404(method: Method, uri: axum::http::Uri, headers: HeaderMap) -> Response {
    let path = uri.path();
    let _ = method;
    if cross_site(&headers) {
        return send_json(StatusCode::FORBIDDEN, &err_msg("cross-site 请求被拒绝"));
    }
    send_json(
        StatusCode::NOT_FOUND,
        &json!({
            "ok": false,
            "error": format!("未知路径：{path}"),
            "hint": "POST /api/call {\"fn\":\"state\",\"args\":{}} · GET /api/help · GET /api/state",
        }),
    )
}

/// 本地 API 路由：`/`、`/api/ping`、`/api/help`、`/api/state`、`/api/call`（`/api` 同义）。
pub fn router(ctx: ApiCtx) -> Router {
    Router::new()
        .route("/", get(handle_ping))
        .route("/api/ping", get(handle_ping))
        .route("/api/help", get(handle_help))
        .route("/api/state", get(handle_state))
        .route("/api/call", get(handle_call_get).post(handle_call_post))
        .route("/api", get(handle_call_get).post(handle_call_post))
        .fallback(handle_404)
        .layer(DefaultBodyLimit::max(API_BODY_MAX + 1024))
        .with_state(ctx)
}

async fn bind_api(port: u16) -> std::io::Result<TcpListener> {
    if port == 0 {
        return TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).await;
    }
    // 旧版 startAPI：EADDRINUSE 时端口顺延 +1，最多试 9 次（多开/残留旧进程时也能起）
    let mut last: Option<std::io::Error> = None;
    for p in port..=port.saturating_add(9) {
        match TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), p)).await {
            Ok(l) => return Ok(l),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("本地 API 绑定失败")))
}

/// 启动后写 `data/api.json`：`{port, host, pid, url, help, at}`（旧格式）。
fn api_payload(port: u16) -> Value {
    json!({
        "port": port,
        "host": API_HOST,
        "pid": std::process::id(),
        "url": format!("http://{API_HOST}:{port}/api/call"),
        "help": format!("http://{API_HOST}:{port}/api/help"),
        "at": hc_base::time::now_iso(),
    })
}

fn write_api_json(data_dir: &Path, port: u16, name: &str) {
    let payload = api_payload(port);
    let _ = std::fs::create_dir_all(data_dir);
    if let Err(e) = hc_service_write_json(&data_dir.join(name), &payload) {
        eprintln!("[api] 写 {name} 失败: {e}");
    }
}

/// 按旧版多实例口径落盘：
/// - 默认端口请求（`port==API_PORT` 或 `port==0` 测试/临时）：写 `api.json`（主实例记录）；
/// - 实际绑定端口不是 7780（被占顺延 / 手工第二实例 `--api-port 7790`）：再写 `api-<实际端口>.json`；
/// - 显式非默认端口（第二实例）只写 `api-<端口>.json`，不覆盖别人的 `api.json`。
fn write_api_files(data_dir: &Path, requested: u16, actual: u16) {
    let default_req = requested == 0 || requested == API_PORT;
    if default_req {
        write_api_json(data_dir, actual, "api.json");
    }
    if actual != API_PORT {
        write_api_json(data_dir, actual, &format!("api-{actual}.json"));
    }
}

/// 原子写 JSON（tmp + rename；与 LAN 的 write_json_atomic 同做法，这里不复用私有实现以免循环依赖）。
fn hc_service_write_json(path: &Path, v: &Value) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let s = serde_json::to_string_pretty(v).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, s.as_bytes())?;
    std::fs::rename(&tmp, path)
}

/// 起本地 API 监听并写 `data/api.json`。`port=0` 用系统临时端口（测试用）；`port>0` 被占自动顺延 +1 最多 9 次。
pub async fn start_api(
    ctx: ApiCtx,
    port: u16,
) -> std::io::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = bind_api(port).await?;
    let addr = listener.local_addr()?;
    let ctx = ApiCtx {
        port: addr.port(),
        ..ctx
    };
    write_api_files(&ctx.data_dir, port, addr.port());
    let app = router(ctx);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((addr, handle))
}
#[cfg(test)]
mod tests {
    use super::*;

    /// help 必须列齐旧版 83 函数名（顺序与基线一致），别漏/别重。
    #[test]
    fn help_lists_all_83_legacy_function_names_in_baseline_order() {
        let h = api_help();
        let rows = h["commands"].as_array().unwrap();
        assert_eq!(rows.len(), 83, "旧基线 83 个函数名");
        let names: Vec<String> = rows
            .iter()
            .map(|r| r[0].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            API_FUNCTION_NAMES
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            "help commands 名字/顺序应与 83 基线一致"
        );
        assert_eq!(h["names"].as_array().unwrap().len(), 83);
        for must in [
            "plan.list",
            "plan.get",
            "plan.addBible",
            "ui.show",
            "dom.probe",
            "notice.get",
        ] {
            assert!(names.iter().any(|n| n == must), "缺 {must}");
        }
        assert!(rows
            .iter()
            .all(|r| r[1].is_string() && r[2].is_string() && !r[2].as_str().unwrap().is_empty()));
    }

    /// P8-1 收尾：金样本 tests/golden/api/help.json（2026-12-20 从运行版抓取）与当前 api_help 对齐。
    #[test]
    fn golden_help_sample_names_and_commands_match() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/golden/api/help.json");
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("读金样本 {} 失败: {e}", path.display()));
        let g: Value = serde_json::from_str(&raw).unwrap();
        let gnames: Vec<String> = g["data"]["names"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            gnames,
            API_FUNCTION_NAMES
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            "金样本 names 顺序应与当前 83 名一致"
        );
        let now = api_help();
        let gcmd = g["data"]["commands"].as_array().unwrap();
        let ncmd = now["commands"]
            .as_array()
            .or_else(|| now["data"]["commands"].as_array())
            .unwrap();
        assert_eq!(gcmd.len(), ncmd.len());
        for (a, b) in gcmd.iter().zip(ncmd.iter()) {
            assert_eq!(a[0], b[0], "命令名顺序应与金样本一致");
        }
    }
}
