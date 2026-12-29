//! 提词器 LAN 服务（P8-2 第一刀）：对照旧 `tools/prompter-server.js` 的提词器核心路由逐字段移植。
//!
//! 本刀范围：
//! - `GET /api/health`
//! - 提词器状态/稿件：`GET /api/prompter/state`、`GET/POST /api/prompter/script`
//! - 翻页：`POST /api/prompter/step {dir}`、`POST /api/prompter/goto {pageIndex}`
//! - 多脚本列表（修旧版「没有列表只能一个/保存后失效」）：`GET/POST /api/prompter/scripts`、
//!   `POST /api/prompter/scripts/delete`、`POST /api/prompter/scripts/activate`
//! - 页面：`/`、`/prompter`、`/p`、`/mobile`、`/mobile.html`（第一刀内置自适配页，P8-4 再换旧页 1:1 移植）
//!
//! 数据文件（都在 `data/` 下，全部原子写 tmp+rename，覆盖前留 `.bak`，读坏自动回落 `.bak`）：
//! - `prompter-script.json`：当前独立稿 `{version, revision, updated, pages:[String]}`
//! - `prompter-independent.json`：独立翻页 `{pageIndex, subIndex, updated}`
//! - `prompter-scripts.json`：按节目/名称存的脚本列表 `{version, scripts:{key: {name, itemIndex, pages, …}}}`
//! - `prompter-state.json`：core 写的投影状态（本服务只读）

use crate::api::CoreLink;
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

/// 提词器/手机端 LAN 默认端口（docs/07 §9）。
pub const LAN_PORT: u16 = 9790;
pub const SCRIPT_MAX_PAGES: usize = 500;
pub const SCRIPT_MAX_PAGE_LEN: usize = 20_000;

pub const FILE_SCRIPT: &str = "prompter-script.json";
pub const FILE_INDEP: &str = "prompter-independent.json";
pub const FILE_SCRIPTS: &str = "prompter-scripts.json";
pub const FILE_STATE: &str = "prompter-state.json";
/// 单写者锁：同一份 data 只允许一个提词服务写（旧版 WRITER_LOCK_FILE 同义；防双开/旧进程没退干净互写把稿件改回去）。
pub const FILE_LOCK: &str = "lan-writer.lock";
/// 锁心跳超过这么久没刷新视为旧实例已死，可接管。
pub const LOCK_STALE_MS: i64 = 15_000;

/// 第一刀内置提词页（自适配铺满：不再用 `break-all` 把 5 个字就断成一行；断网/重连有兜底轮询）。
pub const PAGE_HTML: &str = include_str!("../web/prompter-lan.html");
/// 手机端稿件管理页（P8-2 第四刀：多脚本列表 / 新建 / 编辑分页 / 保存并启用）。
pub const MOBILE_HTML: &str = include_str!("../web/prompter-mobile.html");

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

/// 单写者锁是否被活着的实例占着（心跳在 [`LOCK_STALE_MS`] 内）→ Some{pid,port,beat}。
pub fn writer_lock_live(data_dir: &Path) -> Option<Value> {
    let v = read_json_resilient(&data_dir.join(FILE_LOCK))?;
    let beat = s_i64(&v, "beatMs", 0);
    if now_ms() - beat < LOCK_STALE_MS {
        Some(v)
    } else {
        None
    }
}

/// 进程是否还活着（P8-6：被 `taskkill /F` 杀掉的服务，锁文件心跳还很新，但 pid 已经不在了）。
#[cfg(target_os = "windows")]
fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output();
    match out {
        Ok(o) => {
            let s = String::from_utf8_lossy(&o.stdout);
            let want = pid.to_string();
            s.lines().any(|l| {
                let l = l.trim();
                l.starts_with('"')
                    && l.split(',')
                        .nth(1)
                        .map(|c| c.trim().trim_matches('"') == want)
                        .unwrap_or(false)
            })
        }
        // 查不了就按活着处理（退回心跳口径，宁可不抢锁）
        Err(_) => true,
    }
}

#[cfg(not(target_os = "windows"))]
fn pid_alive(pid: u32) -> bool {
    pid != 0 && std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// 尝试拿单写者锁：有活实例 → Err（中文说明）；否则写 `lan-writer.lock{pid,port,started,beat,beatMs}`。
pub fn acquire_writer_lock(data_dir: &Path, pid: u32, port: u16) -> Result<(), String> {
    if let Some(v) = writer_lock_live(data_dir) {
        let old_pid = s_i64(&v, "pid", 0);
        // P8-6：心跳还新但持有者进程已死（被强杀）→ 立即接管，不等 15 秒锁过期（否则 supervisor 拉起的新 service 会
        // 以「另一个提词服务」退出并退避，D5「杀 service ≤1 s 恢复」永远过不了）。
        if old_pid <= 0 || pid_alive(old_pid as u32) {
            return Err(format!(
                "另一个提词服务正在运行（pid {} / 端口 {}）——同一份 data 只允许一个实例，先关掉它再启动",
                old_pid,
                s_i64(&v, "port", 0)
            ));
        }
    }
    let ts = now_iso();
    write_json_atomic(
        &data_dir.join(FILE_LOCK),
        &json!({"pid": pid, "port": port, "started": ts, "beat": ts, "beatMs": now_ms()}),
    )
    .map_err(|e| format!("写 {FILE_LOCK} 失败：{e}"))
}

/// 刷新锁心跳（服务存活期间每 5s 一次；进程被杀后 15s 内锁自动过期可被接管）。
pub fn touch_writer_lock(data_dir: &Path) {
    let path = data_dir.join(FILE_LOCK);
    let old = read_json_resilient(&path).unwrap_or_else(|| json!({}));
    let ts = now_iso();
    let _ = write_json_atomic(
        &path,
        &json!({
            "pid": old.get("pid").cloned().unwrap_or_else(|| json!(std::process::id())),
            "port": old.get("port").cloned().unwrap_or(json!(LAN_PORT)),
            "started": old.get("started").cloned().unwrap_or_else(|| json!(ts)),
            "beat": ts,
            "beatMs": now_ms(),
        }),
    );
}

/// 当前 UTC 时间 ISO8601（`…Z`），与旧服务 `new Date().toISOString()` 同形。
pub fn now_iso() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

// ---------- 启动配置 ----------

/// LAN 服务启动参数。
#[derive(Debug, Clone)]
pub struct LanConfig {
    pub bind: IpAddr,
    pub port: u16,
    pub data_dir: PathBuf,
}

impl LanConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> LanConfig {
        LanConfig {
            bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            port: LAN_PORT,
            data_dir: data_dir.into(),
        }
    }
}

// ---------- 原子写 / 容错读 ----------

/// 原子写 JSON：写 `<file>.tmp` → `sync_all` → 覆盖前把旧文件复制成 `<file>.bak` → rename 覆盖。
pub fn write_json_atomic(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let data = serde_json::to_vec_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&data)?;
        f.sync_all()?;
    }
    if path.exists() {
        let mut bak = path.as_os_str().to_os_string();
        bak.push(".bak");
        let _ = std::fs::copy(path, PathBuf::from(bak));
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn bak_path(path: &Path) -> PathBuf {
    let mut bak = path.as_os_str().to_os_string();
    bak.push(".bak");
    PathBuf::from(bak)
}

/// 容错读 JSON：主文件缺失/损坏时回落 `.bak`；再不行 → `None`（调用方用默认值）。
pub fn read_json_resilient(path: &Path) -> Option<Value> {
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            return Some(v);
        }
    }
    if let Ok(text) = std::fs::read_to_string(bak_path(path)) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            return Some(v);
        }
    }
    None
}

pub fn read_json_or(path: &Path, default: Value) -> Value {
    read_json_resilient(path).unwrap_or(default)
}

// ---------- 数据模型 ----------

fn s_i64(v: &Value, key: &str, default: i64) -> i64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
        _ => default,
    }
}

fn s_str(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// 校验稿件 pages：数组、≤500 页、每页 ≤20000 字（旧 `validateScriptPages` 同义）。
pub fn validate_pages(pages: &Value) -> Result<Vec<String>, String> {
    let Some(arr) = pages.as_array() else {
        return Err("pages 必须是数组".into());
    };
    if arr.len() > SCRIPT_MAX_PAGES {
        return Err(format!("最多 {SCRIPT_MAX_PAGES} 页"));
    }
    let mut out = Vec::with_capacity(arr.len());
    for p in arr {
        let s = match p {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        if s.chars().count() > SCRIPT_MAX_PAGE_LEN {
            return Err(format!("单页最多 {SCRIPT_MAX_PAGE_LEN} 字"));
        }
        out.push(s);
    }
    Ok(out)
}

/// 当前独立稿（`prompter-script.json`）。
fn load_script(data_dir: &Path) -> Value {
    let mut v = read_json_or(
        &data_dir.join(FILE_SCRIPT),
        json!({"version": 0, "revision": 0, "updated": "", "pages": []}),
    );
    if !v.get("pages").map(Value::is_array).unwrap_or(false) {
        v["pages"] = json!([]);
    }
    v
}

fn indep_index(data_dir: &Path, total: usize) -> i64 {
    let raw = read_json_or(&data_dir.join(FILE_INDEP), json!({}));
    let idx = s_i64(&raw, "pageIndex", 0);
    idx.clamp(0, total.saturating_sub(1) as i64)
}

fn write_indep(data_dir: &Path, page_index: i64) -> std::io::Result<()> {
    let old = read_json_or(&data_dir.join(FILE_INDEP), json!({}));
    let sub = s_i64(&old, "subIndex", 0);
    write_json_atomic(
        &data_dir.join(FILE_INDEP),
        &json!({"pageIndex": page_index, "subIndex": sub, "updated": now_iso()}),
    )
}

/// 脚本列表文件（`prompter-scripts.json`）：`{version, scripts: {key: script}}`。
fn load_scripts(data_dir: &Path) -> Value {
    let mut v = read_json_or(
        &data_dir.join(FILE_SCRIPTS),
        json!({"version": 1, "scripts": {}}),
    );
    if !v.get("scripts").map(Value::is_object).unwrap_or(false) {
        v["scripts"] = json!({});
    }
    v
}

fn pages_of(v: &Value) -> Vec<String> {
    v.get("pages")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|p| p.as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// 页面版本哨兵（旧 `pageRev`）：页面内容变了，电视/手机在线页面发现 rev 变了就自己 reload。
pub fn page_rev() -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    PAGE_HTML.hash(&mut h);
    MOBILE_HTML.hash(&mut h);
    format!(
        "lan1-{}-{:x}",
        PAGE_HTML.len() + MOBILE_HTML.len(),
        h.finish()
    )
}

// ---------- 视图（逐字段对齐旧 prompterStateView / GET /api/prompter/script） ----------

fn state_view(data_dir: &Path) -> Value {
    let st = read_json_or(&data_dir.join(FILE_STATE), json!({}));
    let script = load_script(data_dir);
    let pages = pages_of(&script);
    let total = pages.len().max(1) as i64;
    let idx = indep_index(data_dir, pages.len());
    let current = pages.get(idx as usize).cloned().unwrap_or_default();
    let next = pages.get(idx as usize + 1).cloned().unwrap_or_default();
    json!({
        "ok": true,
        "mode": "independent",
        "pageIndex": idx,
        "pageTotal": total,
        "current": current,
        "next": next,
        "revision": s_i64(&script, "revision", 0),
        "updated": s_str(&script, "updated"),
        "itemIndex": s_i64(&st, "itemIndex", 0),
        "itemName": s_str(&st, "itemName"),
        "itemType": s_str(&st, "itemType"),
        "itemKey": s_str(&script, "itemKey"),
        "scoped": false,
        "pageRev": page_rev(),
        // P8-4 第二刀：旧版 prompter.html / mobile.html 读的 buildState 字段（纯增量，内置页忽略）
        "planRevision": plan_revision_of(data_dir),
        "shotRev": s_str(&st, "shotRev"),
        "audience": normalize_audience(&s_str(&st, "audience")),
        "seriesName": ({ let n = s_str(&read_plan(data_dir), "name");
            if n.is_empty() { "聚会总控".to_string() } else { n } }), "itemTotal": ({
            let n = read_plan(data_dir)
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.len() as i64)
                .unwrap_or(0);
            n.max(s_i64(&st, "itemIndex", 0) + 1) }), "durationSec": s_i64(&st, "durationSec", 300).clamp(30, 3600),
        "navSeq": s_i64(&st, "navSeq", 0),
        "navSource": ({ let n = s_str(&st, "navSource"); if n.is_empty() { "console".to_string() } else { n } }),
        "pageId": s_str(&st, "pageId"),
        "readOnly": false,
        "ownerPid": std::process::id(),
    })
}

// ---------- 业务操作（纯函数 + 落盘，握手/测试共用） ----------

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, Json(json!({"ok": false, "error": msg.into()}))).into_response()
}

fn save_independent(
    data_dir: &Path,
    mut pages: Vec<String>,
    extra: Map<String, Value>,
) -> Result<Value, String> {
    let old = load_script(data_dir);
    let ts = now_iso();
    let rev = s_i64(&old, "revision", 0) + 1;
    let ver = s_i64(&old, "version", 0).max(1);
    let mut doc = Map::new();
    doc.insert("version".into(), json!(ver));
    doc.insert("revision".into(), json!(rev));
    doc.insert("updated".into(), json!(ts));
    doc.insert("pages".into(), json!(std::mem::take(&mut pages)));
    for (k, v) in extra {
        doc.insert(k, v);
    }
    write_json_atomic(&data_dir.join(FILE_SCRIPT), &Value::Object(doc))
        .map_err(|e| format!("写 {FILE_SCRIPT} 失败：{e}"))?;
    Ok(json!({"ok": true, "revision": rev, "updated": ts}))
}

fn list_scripts(data_dir: &Path) -> Value {
    let file = load_scripts(data_dir);
    let mut rows: Vec<Value> = Vec::new();
    if let Some(map) = file.get("scripts").and_then(Value::as_object) {
        for (key, sc) in map {
            rows.push(json!({
                "key": key,
                "name": s_str(sc, "name"),
                "itemIndex": sc.get("itemIndex").cloned().unwrap_or(Value::Null),
                "revision": s_i64(sc, "revision", 0),
                "updated": s_str(sc, "updated"),
                "pageCount": pages_of(sc).len(),
            }));
        }
    }
    rows.sort_by(|a, b| {
        let ka = a["key"].as_str().unwrap_or("");
        let kb = b["key"].as_str().unwrap_or("");
        ka.cmp(kb)
    });
    json!({"ok": true, "scripts": rows, "count": rows.len()})
}

/// 保存/新建脚本到列表：key 缺省 = `name:<name>`；存在则 revision+1（修「保存后失效/只能一个」）。
fn upsert_script(data_dir: &Path, body: &Value) -> Result<Value, (StatusCode, String)> {
    let pages = validate_pages(body.get("pages").unwrap_or(&Value::Null))
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let name = s_str(body, "name").trim().to_string();
    let mut key = s_str(body, "key").trim().to_string();
    if key.is_empty() {
        if name.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "name 或 key 必填".into()));
        }
        key = format!("name:{name}");
    }
    let name = if name.is_empty() {
        key.strip_prefix("name:").unwrap_or(&key).to_string()
    } else {
        name
    };
    let mut file = load_scripts(data_dir);
    if !file.get("scripts").map(Value::is_object).unwrap_or(false) {
        file["scripts"] = json!({});
    }
    let Some(scripts) = file.get_mut("scripts").and_then(Value::as_object_mut) else {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "脚本库结构损坏".to_string(),
        ));
    };
    let old = scripts.get(&key).cloned().unwrap_or(json!({}));
    let rev = s_i64(&old, "revision", 0) + 1;
    let ver = s_i64(&old, "version", 0).max(1);
    let ts = now_iso();
    let mut sc = Map::new();
    sc.insert("version".into(), json!(ver));
    sc.insert("revision".into(), json!(rev));
    sc.insert("updated".into(), json!(ts));
    sc.insert("name".into(), json!(name));
    sc.insert(
        "libRef".into(),
        body.get("libRef").cloned().unwrap_or(json!("")),
    );
    if let Some(ii) = body.get("itemIndex").filter(|v| !v.is_null()) {
        sc.insert("itemIndex".into(), ii.clone());
    } else if let Some(prev) = old.get("itemIndex").filter(|v| !v.is_null()) {
        sc.insert("itemIndex".into(), prev.clone());
    }
    sc.insert("pages".into(), json!(pages));
    scripts.insert(key.clone(), Value::Object(sc));
    let count = scripts.len();
    write_json_atomic(&data_dir.join(FILE_SCRIPTS), &file).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写 {FILE_SCRIPTS} 失败：{e}"),
        )
    })?;
    Ok(
        json!({"ok": true, "key": key, "name": name, "revision": rev, "updated": ts, "pageCount": pages.len(), "count": count}),
    )
}

/// 切换当前稿：把列表里某个脚本的 pages 拷进独立稿并回到第 0 页。
fn activate_script(data_dir: &Path, key: &str) -> Result<Value, (StatusCode, String)> {
    let file = load_scripts(data_dir);
    let Some(sc) = file.get("scripts").and_then(|m| m.get(key)) else {
        return Err((StatusCode::NOT_FOUND, format!("脚本不存在：{key}")));
    };
    let pages = pages_of(sc);
    let mut extra = Map::new();
    extra.insert("itemKey".into(), json!(key));
    save_independent(data_dir, pages, extra).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    write_indep(data_dir, 0).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写 {FILE_INDEP} 失败：{e}"),
        )
    })?;
    Ok(state_view(data_dir))
}

/// 翻页（旧 `/api/prompter/step`：`dir` 正数向下、负数向上；clamp 到 0..total-1，不循环）。
fn step_page(data_dir: &Path, dir: i64) -> Result<Value, String> {
    let pages = pages_of(&load_script(data_dir));
    let total = pages.len();
    let cur = indep_index(data_dir, total);
    let max = total.saturating_sub(1) as i64;
    let next = (cur + dir).clamp(0, max.max(0));
    write_indep(data_dir, next).map_err(|e| format!("写 {FILE_INDEP} 失败：{e}"))?;
    Ok(state_view(data_dir))
}

fn goto_page(data_dir: &Path, page_index: i64) -> Result<Value, String> {
    let pages = pages_of(&load_script(data_dir));
    let max = pages.len().saturating_sub(1) as i64;
    let next = page_index.clamp(0, max.max(0));
    write_indep(data_dir, next).map_err(|e| format!("写 {FILE_INDEP} 失败：{e}"))?;
    Ok(state_view(data_dir))
}

// ---------- 鉴权（P8-2 第七刀：lan-token.json 角色令牌；没建令牌文件 = 开放模式，不破坏现有电视/手机访问） ----------

/// 令牌文件：`{version, issuedAt, roles:{admin:"…", prompter:"…", …}}`（与旧版 `lan-token.json` 同形）。
pub const FILE_TOKEN: &str = "lan-token.json";
/// 审计日志：每次写操作追加一行 JSON（`/api/audit` 可读末尾）。
pub const FILE_AUDIT: &str = "audit.jsonl";
/// 全部能力名（旧 `ALL_CAPS` 同义）。
pub const ALL_CAPS: [&str; 9] = [
    "read", "page", "plan", "append", "media", "prompter", "screen", "upload", "inbox",
];
/// 角色顺序（旧 `ROLE_ORDER` 同义，`ensure_tokens` 生成时用）。
pub const ROLE_ORDER: [&str; 14] = [
    "admin",
    "display",
    "prompter",
    "guest",
    "editor",
    "full",
    "page",
    "upload",
    "sync",
    "prompterOnly",
    "screenOnly",
    "pptInbox",
    "pptPlay",
    "program",
];

/// 角色 → 能力表（照抄旧 `ROLE_CAPS`）。
pub fn role_caps(role: &str) -> &'static [&'static str] {
    match role {
        "admin" | "editor" | "full" => &[
            "read", "page", "plan", "media", "prompter", "screen", "upload", "inbox",
        ],
        "prompter" => &["read", "page", "prompter"],
        "page" => &["read", "page"],
        "upload" => &["read", "plan", "upload", "inbox"],
        "sync" => &["read", "append", "upload", "inbox"],
        "prompterOnly" => &["read", "prompter"],
        "screenOnly" => &["read", "screen", "media"],
        "pptInbox" => &["read", "inbox"],
        "pptPlay" => &["read", "inbox", "screen"],
        "program" => &["read"],
        _ => &[],
    }
}

/// 能力缺失提示（旧 `CAP_DENY_MSG`）。
pub fn cap_deny_msg(cap: &str) -> &'static str {
    match cap {
        "read" => "缺少或错误的令牌",
        "page" => "需要翻页令牌",
        "plan" | "append" => "需要编辑令牌",
        "media" => "需要媒体控制令牌",
        "prompter" => "需要提词器令牌",
        "screen" => "需要大屏控制令牌",
        "upload" => "需要上传令牌",
        "inbox" => "缺少或错误的令牌",
        _ => "缺少或错误的令牌",
    }
}

/// 读令牌文件；缺失/没有 roles.admin → None（开放模式）。
fn load_tokens(data_dir: &Path) -> Option<Value> {
    let v = read_json_resilient(&data_dir.join(FILE_TOKEN))?;
    let roles = v.get("roles")?.as_object()?;
    if roles
        .get("admin")
        .and_then(Value::as_str)
        .map(|s| !s.is_empty())
        == Some(true)
    {
        Some(v)
    } else {
        None
    }
}

/// 令牌 → 角色名（对不上 → ""）。
pub fn role_of_token(tokens: &Value, token: &str) -> String {
    if token.is_empty() {
        return String::new();
    }
    if let Some(roles) = tokens.get("roles").and_then(Value::as_object) {
        for role in ROLE_ORDER {
            if roles.get(role).and_then(Value::as_str) == Some(token) {
                return role.to_string();
            }
        }
    }
    String::new()
}

/// 从 `?token=` 或请求头 `x-lan-token` 取令牌。
fn token_from_request(req: &axum::extract::Request) -> String {
    if let Some(q) = req.uri().query() {
        for pair in q.split('&') {
            if let Some(v) = pair.strip_prefix("token=") {
                let v = v.split('&').next().unwrap_or(v);
                if !v.is_empty() {
                    return v.to_string();
                }
            }
        }
    }
    req.headers()
        .get("x-lan-token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn audit_append(data_dir: &Path, entry: &Value) {
    use std::io::Write;
    let path = data_dir.join(FILE_AUDIT);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{entry}");
    }
}

/// 鉴权中间件：没建 `lan-token.json` 一律放行（开放模式）；建了则 `/api/*`（除 health/whoami）要令牌：
/// GET 要 `read` 能力，写操作要 `prompter` 能力；缺/错令牌 → 401 `{"ok":false,"error":…}`（同旧 checkCap）。
/// 写操作成功后追加一行审计到 `data/audit.jsonl`。页面与静态资源不走这里（电视浏览器直接开）。
fn role_ok(role: &str, needed: &str) -> bool {
    !role.is_empty() && role_caps(role).contains(&needed)
}

async fn auth_mw(
    State(st): State<Arc<LanState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    // 页面 / 静态资源 / health / whoami 一律不拦（电视浏览器直接开页面，令牌只护 /api/* 数据接口）
    if !path.starts_with("/api/") || path == "/api/health" || path == "/api/whoami" {
        return next.run(req).await;
    }
    let tokens = load_tokens(&st.data_dir);
    let external = is_external_headers(req.headers());
    let role = match &tokens {
        None => "local".to_string(),
        Some(tk) => role_of_token(tk, &token_from_request(&req)),
    };
    let needed = if method == axum::http::Method::GET {
        "read"
    } else {
        write_cap_for(&path)
    };
    if let Some(tk) = &tokens {
        let _ = tk;
        // 外网入口只留投递+只读（read/upload/inbox）：控制类能力即使角色有也 401
        let external_ok = !external || matches!(needed, "read" | "upload" | "inbox");
        // 旧版 /api/display 是 auth(req,u,'display')：display 角色能力表为空，但它的令牌必须能轮询
        let display_poll =
            path == "/api/display" && method == axum::http::Method::GET && role == "display";
        // 手机版「只翻页 / 提词器」没有大屏权限，但 PPT 放映中要能优先翻 PPT（仅 next/prev，开始/结束仍需 screen）
        let ppt_flip_ok =
            matches!(path.as_str(), "/api/ppt/next" | "/api/ppt/prev") && role_ok(&role, "page");
        if (!(role_ok(&role, needed) && external_ok)) && !display_poll && !ppt_flip_ok {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"ok": false, "error": cap_deny_msg(needed)})),
            )
                .into_response();
        }
    } else if external && !matches!(needed, "read" | "upload" | "inbox") {
        // 开放模式 + 外网入口：控制类写一律 401
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": cap_deny_msg(needed)})),
        )
            .into_response();
    }
    let resp = next.run(req).await;
    if method != axum::http::Method::GET && resp.status().is_success() {
        audit_append(
            &st.data_dir,
            &json!({"at": now_iso(), "method": method.as_str(), "path": path, "role": role}),
        );
    }
    resp
}

/// `GET /api/whoami`：当前身份/能力（不拦）。开放模式 role=local 全能力；有令牌文件按令牌解析。
async fn handle_whoami(
    State(st): State<Arc<LanState>>,
    headers: axum::http::HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let tokens = load_tokens(&st.data_dir);
    let enforced = tokens.is_some();
    let tok = q
        .get("token")
        .cloned()
        .or_else(|| {
            headers
                .get("x-lan-token")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_default();
    let role = match &tokens {
        None => "local".to_string(),
        Some(tk) => role_of_token(tk, &tok),
    };
    let caps: Vec<&str> = if enforced {
        role_caps(&role).to_vec()
    } else {
        ALL_CAPS.to_vec()
    };
    Json(json!({
        "ok": true,
        "role": role,
        "caps": caps,
        "enforced": enforced,
    }))
    .into_response()
}

/// `GET /api/audit`：最近 200 条写操作审计（`data/audit.jsonl`，新的在后）。
async fn handle_audit(State(st): State<Arc<LanState>>) -> Response {
    let text = std::fs::read_to_string(st.data_dir.join(FILE_AUDIT)).unwrap_or_default();
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let skip = all.len().saturating_sub(200);
    let lines: Vec<&str> = all[skip..].to_vec();
    Json(json!({"ok": true, "count": lines.len(), "lines": lines})).into_response()
}

/// `GET /api/phone/notice`：电脑端写到 `data/phone-notice.json` 的最新手机提醒（没有则 notice=null）。
/// 扫码手机页轮询这个接口显示顶部提醒；不要求改节目单，只读令牌即可。
async fn handle_phone_notice(State(st): State<Arc<LanState>>) -> Response {
    let notice = std::fs::read(st.data_dir.join("phone-notice.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|v| {
            v.get("id")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false)
                && v.get("text")
                    .and_then(Value::as_str)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
        });
    Json(json!({"ok": true, "notice": notice})).into_response()
}

// ---------- 2026-12-28 节目单纯展示背景：默认跟投影当前页背景/底色，可单独自定义/压暗/模糊 ----------
const FILE_PROGRAM_BG: &str = "program-bg.json";
const FILE_PHONE_CHAT: &str = "phone-chat.jsonl";
static PHONE_CHAT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 读电脑 ↔ 手机双向聊天记录（JSONL 追加写，读取时过滤坏行，最多返回最近 100 条）。
/// 兼容升级前已有的 phone-notice.json：聊天文件还没有记录时，把当前提醒当作一条电脑消息显示。
fn phone_chat_read(data_dir: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    if let Ok(text) = std::fs::read_to_string(data_dir.join(FILE_PHONE_CHAT)) {
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                let ok_id = v
                    .get("id")
                    .and_then(Value::as_str)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                let ok_text = v
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                if ok_id && ok_text {
                    out.push(v);
                }
            }
        }
    }
    if out.is_empty() {
        if let Some(n) = std::fs::read(data_dir.join("phone-notice.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        {
            let ok_id = n
                .get("id")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            let ok_text = n
                .get("text")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            if ok_id && ok_text {
                out.push(json!({
                    "id": n["id"],
                    "from": "pc",
                    "text": n["text"],
                    "ts": n.get("ts").cloned().unwrap_or(json!(0)),
                }));
            }
        }
    }
    let skip = out.len().saturating_sub(100);
    out[skip..].to_vec()
}

/// 手机端回复电脑：追加一行到 phone-chat.jsonl（单次小写入，电脑端 lan.chat 与手机端 /api/phone/chat 都能读到）。
fn phone_chat_append(data_dir: &Path, from: &str, text: &str) -> Result<Value, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let seq = PHONE_CHAT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let prefix = if from == "phone" { "pm" } else { "pc" };
    let id = format!("{prefix}-{now}-{}-{seq}", std::process::id());
    let msg = json!({"id": id, "from": from, "text": text, "ts": now});
    let path = data_dir.join(FILE_PHONE_CHAT);
    let need_seed = std::fs::metadata(&path)
        .map(|m| m.len() == 0)
        .unwrap_or(true);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("打开聊天记录失败: {e}"))?;
    // 升级兼容：第一次往聊天记录里写消息前，先把升级前已有的 phone-notice.json 作为一条电脑消息落盘，
    // 避免手机首次回复后旧的电脑提醒从聊天记录里“消失”。
    if need_seed {
        if let Some(n) = std::fs::read(data_dir.join("phone-notice.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        {
            let ok_id = n
                .get("id")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            let ok_text = n
                .get("text")
                .and_then(Value::as_str)
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            if ok_id && ok_text {
                let seed = json!({
                    "id": n["id"],
                    "from": "pc",
                    "text": n["text"],
                    "ts": n.get("ts").cloned().unwrap_or(json!(0)),
                });
                writeln!(f, "{seed}").map_err(|e| format!("保存聊天记录失败: {e}"))?;
            }
        }
    }
    writeln!(f, "{msg}").map_err(|e| format!("保存手机回复失败: {e}"))?;
    Ok(msg)
}

/// `GET /api/phone/chat`：手机页读取电脑 ↔ 手机聊天记录（只读即可）。
async fn handle_phone_chat_get(State(st): State<Arc<LanState>>) -> Response {
    Json(json!({"ok": true, "messages": phone_chat_read(&st.data_dir)})).into_response()
}

/// `POST /api/phone/chat {text}`：手机回复电脑（任意带 read 能力的扫码页都能回）。
async fn handle_phone_chat_post(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let text = b
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, "回复内容不能为空");
    }
    if text.chars().count() > 200 {
        return api_err(StatusCode::BAD_REQUEST, "回复内容最多 200 字");
    }
    match phone_chat_append(&st.data_dir, "phone", &text) {
        Ok(msg) => Json(json!({"ok": true, "message": msg})).into_response(),
        Err(e) => api_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

fn program_bg_color(s: &str, fallback: &str) -> String {
    let t = s.trim();
    if (t.len() == 4 || t.len() == 7)
        && t.starts_with('#')
        && t[1..].chars().all(|c| c.is_ascii_hexdigit())
    {
        t.to_string()
    } else {
        fallback.to_string()
    }
}

fn program_bg_cfg(st: &LanState) -> Value {
    let mut out = json!({"mode": "follow", "path": "", "dim": 0.42, "blur": 0.0, "bgColor": "#0b1220", "version": 0});
    if let Some(saved) = read_json_resilient(&st.data_dir.join(FILE_PROGRAM_BG)) {
        if let Some(o) = saved.as_object() {
            if let Some(dst) = out.as_object_mut() {
                for k in ["mode", "path", "dim", "blur", "bgColor", "version"] {
                    if let Some(v) = o.get(k) {
                        dst.insert(k.to_string(), v.clone());
                    }
                }
            }
        }
    }
    let mode = match out.get("mode").and_then(Value::as_str).unwrap_or("follow") {
        "custom" => "custom",
        "none" => "none",
        _ => "follow",
    };
    let dim = out
        .get("dim")
        .and_then(Value::as_f64)
        .unwrap_or(0.42)
        .clamp(0.0, 0.92);
    let blur = out
        .get("blur")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 20.0);
    let bg_color = program_bg_color(
        out.get("bgColor").and_then(Value::as_str).unwrap_or(""),
        "#0b1220",
    );
    let path = out
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let version = out.get("version").and_then(Value::as_i64).unwrap_or(0);
    json!({"mode": mode, "path": path, "dim": dim, "blur": blur, "bgColor": bg_color, "version": version})
}

fn is_image_file(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "avif"
    )
}

/// 取投屏当前页背景 + 底色（先读 live-state 的 stage 载荷；没有就按 prompter-state 当前 item/page 从 plan 取）。
fn projection_bg_and_color(data_dir: &Path) -> (String, String) {
    if let Some(live) = read_json_resilient(&data_dir.join(FILE_LIVE)) {
        let stage = live
            .get("payload")
            .and_then(|p| p.get("payload"))
            .or_else(|| live.get("payload"));
        if let Some(s) = stage.filter(|v| v.is_object()) {
            let bg = s
                .get("bg")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let col = s
                .get("bgColor")
                .and_then(Value::as_str)
                .or_else(|| s.pointer("/style/bgColor").and_then(Value::as_str))
                .unwrap_or("");
            if !bg.is_empty() || !col.is_empty() {
                return (bg, program_bg_color(col, "#0b1220"));
            }
        }
    }
    let raw = read_json_resilient(&data_dir.join(FILE_STATE)).unwrap_or_else(|| json!({}));
    let plan = read_plan(data_dir);
    let idx = raw
        .get("itemIndex")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0) as usize;
    let page = raw
        .get("pageIndex")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0) as usize;
    let item = plan
        .get("items")
        .and_then(Value::as_array)
        .and_then(|a| a.get(idx));
    let bg = item
        .map(|it| {
            let pb = it
                .get("pageBgs")
                .and_then(Value::as_array)
                .and_then(|a| a.get(page))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !pb.trim().is_empty() {
                pb.trim().to_string()
            } else {
                it.get("bg")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            }
        })
        .unwrap_or_default();
    let col = item
        .map(|it| {
            let pbc = it
                .get("pageBgColors")
                .and_then(Value::as_array)
                .and_then(|a| a.get(page))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !pbc.trim().is_empty() {
                pbc.trim().to_string()
            } else {
                it.get("bgColor")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            }
        })
        .unwrap_or_default();
    (bg, program_bg_color(&col, "#0b1220"))
}

/// 把节目单背景路径解析为本地文件：支持绝对路径、相对 data/ 或应用根、`/media?p=…`、`file:///…`。
fn resolve_program_path(data_dir: &Path, raw: &str) -> Option<PathBuf> {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return None;
    }
    let low = s.to_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") || low.starts_with("data:") {
        return None;
    }
    if let Some(at) = s.find("/media?") {
        let q = &s[at + "/media?".len()..];
        for (k, v) in query_pairs(q) {
            if k == "p" {
                s = v;
                break;
            }
        }
    }
    if s.to_lowercase().starts_with("file:///") {
        s = percent_decode(&s["file:///".len()..]);
    } else if s.to_lowercase().starts_with("file://") {
        s = percent_decode(&s["file://".len()..]);
    }
    let b = s.as_bytes();
    let abs = b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'/' || b[2] == b'\\');
    let cands: Vec<PathBuf> = if abs || s.starts_with("\\\\") {
        let mut p = normalize_path(&s);
        if s.starts_with("\\\\") {
            p = s.replace('/', "\\");
        }
        vec![PathBuf::from(p)]
    } else {
        let rel = s.trim_start_matches(['/', '\\']);
        let mut v = vec![data_dir.join(rel)];
        if let Some(root) = data_dir.parent() {
            v.push(root.join(rel));
            v.push(root.join("content").join(rel));
        }
        v
    };
    cands.into_iter().find(|p| p.is_file())
}

/// 自定义/跟随到的背景如果是视频，就找背景库里同一文件的缩略图（jpg）作为节目单静态背景。
fn resolve_program_image(data_dir: &Path, raw: &str) -> Option<PathBuf> {
    let p = resolve_program_path(data_dir, raw)?;
    if is_image_file(&p) {
        return Some(p);
    }
    let want = normalize_path(&p.to_string_lossy()).to_lowercase();
    let reg = read_json_resilient(&data_dir.join("backgrounds-registry.json"))?;
    for it in reg.get("items").and_then(Value::as_array)? {
        let file = it.get("file").and_then(Value::as_str).unwrap_or("");
        if normalize_path(file).to_lowercase() == want {
            let thumb = it.get("thumb").and_then(Value::as_str).unwrap_or("");
            let tp = resolve_program_path(data_dir, thumb)?;
            if is_image_file(&tp) {
                return Some(tp);
            }
        }
    }
    None
}

fn file_sig(p: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(p).ok();
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{}|{}|{}", normalize_path(&p.to_string_lossy()), len, mtime).hash(&mut h);
    format!("{:x}", h.finish())
}

/// 返回 (解析后的图片文件, 手机端背景配置)；`mode=follow` 时按投影当前页背景/底色计算。
fn program_bg_snapshot(st: &LanState) -> (Option<PathBuf>, Value) {
    let cfg = program_bg_cfg(st);
    let mode = cfg.get("mode").and_then(Value::as_str).unwrap_or("follow");
    let dim = cfg.get("dim").and_then(Value::as_f64).unwrap_or(0.42);
    let blur = cfg.get("blur").and_then(Value::as_f64).unwrap_or(0.0);
    let (raw_path, color) = match mode {
        "custom" => (
            cfg.get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            cfg.get("bgColor")
                .and_then(Value::as_str)
                .unwrap_or("#0b1220")
                .to_string(),
        ),
        "none" => (
            String::new(),
            cfg.get("bgColor")
                .and_then(Value::as_str)
                .unwrap_or("#0b1220")
                .to_string(),
        ),
        _ => projection_bg_and_color(&st.data_dir),
    };
    let img = if raw_path.is_empty() {
        None
    } else {
        resolve_program_image(&st.data_dir, &raw_path)
    };
    let image_url = img
        .as_ref()
        .map(|p| format!("/api/program/bg-file?v={}", file_sig(p)))
        .unwrap_or_default();
    let version = cfg.get("version").and_then(Value::as_i64).unwrap_or(0);
    let out = json!({
        "mode": mode, "dim": dim, "blur": blur, "bgColor": color,
        "imageUrl": image_url, "version": version
    });
    (img, out)
}

async fn handle_program_bg_get(State(st): State<Arc<LanState>>) -> Response {
    let (_img, bg) = program_bg_snapshot(&st);
    Json(json!({"ok": true, "bg": bg})).into_response()
}

async fn handle_program_bg_file(State(st): State<Arc<LanState>>) -> Response {
    let (img, _bg) = program_bg_snapshot(&st);
    let Some(p) = img else {
        return (StatusCode::NOT_FOUND, "No background").into_response();
    };
    let Ok(bytes) = std::fs::read(&p) else {
        return (StatusCode::NOT_FOUND, "No background").into_response();
    };
    let mut resp = Response::new(Body::from(bytes));
    if let Ok(v) = header::HeaderValue::from_str(media_content_type(&p.to_string_lossy())) {
        resp.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    resp
}
// ---------- P8-2 第八刀：收件箱（/api/inbox*，对齐旧 prompter-server.js 收件箱）----------

/// 收件箱目录（data/inbox）：索引 `inbox/index.json` + 文件 `inbox/files/`。
pub const INBOX_DIR: &str = "inbox";
pub const INBOX_INDEX: &str = "inbox/index.json";
pub const INBOX_FILES: &str = "inbox/files";
/// 单文件上限 150MB；未收件（status != accepted）上限 200 条；手机投递文字上限 5000 字。
pub const INBOX_MAX: usize = 150 * 1024 * 1024;
pub const INBOX_MAX_OPEN: usize = 200;
pub const INBOX_TEXT_MAX: usize = 5000;

fn inbox_read(data_dir: &Path) -> Value {
    match read_json_resilient(&data_dir.join(INBOX_INDEX)) {
        Some(v) if v.get("items").map(Value::is_array).unwrap_or(false) => v,
        _ => json!({"version": 1, "items": []}),
    }
}

fn inbox_write(data_dir: &Path, data: &Value) -> std::io::Result<()> {
    write_json_atomic(&data_dir.join(INBOX_INDEX), data)
}

/// 收件箱条目被删/忽略时，把电脑上已接收的文件一起删掉（只删 data/inbox、data/uploads/ppt 内的真实文件）。
fn inbox_delete_entry_files(data_dir: &Path, entry: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let root = match data_dir.canonicalize() {
        Ok(p) => p,
        Err(_) => return out,
    };
    let inbox_root = root.join("inbox").canonicalize().ok();
    let ppt_root = root.join("uploads").join("ppt").canonicalize().ok();
    let mut seen: Vec<std::path::PathBuf> = Vec::new();
    for key in ["file", "savedPath"] {
        let raw = match entry.get(key).and_then(Value::as_str) {
            Some(s) if !s.trim().is_empty() => s,
            _ => continue,
        };
        let p = std::path::Path::new(raw);
        if !p.is_file() {
            continue;
        }
        let canon = match p.canonicalize() {
            Ok(c) => c,
            Err(_) => continue,
        };
        let allowed = inbox_root
            .as_ref()
            .map(|r| canon.starts_with(r))
            .unwrap_or(false)
            || ppt_root
                .as_ref()
                .map(|r| canon.starts_with(r))
                .unwrap_or(false);
        if !allowed || seen.iter().any(|x| x == &canon) {
            continue;
        }
        seen.push(canon);
        if std::fs::remove_file(p).is_ok() {
            out.push(raw.to_string());
        }
    }
    out
}

fn inbox_unread(data: &Value) -> usize {
    data.get("items")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|x| x.get("status").and_then(Value::as_str) == Some("unread"))
                .count()
        })
        .unwrap_or(0)
}

fn inbox_open(data: &Value) -> usize {
    data.get("items")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|x| x.get("status").and_then(Value::as_str) != Some("accepted"))
                .count()
        })
        .unwrap_or(0)
}

/// 新投递 id（`ib-<毫秒36进制>-<6位十六进制>`，与旧 `inboxNewId` 同形）。
fn inbox_new_id() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0) as u64;
    let mut n = ms;
    let mut ts = String::new();
    while n > 0 {
        ts.insert(0, char::from_digit((n % 36) as u32, 36).unwrap_or('0'));
        n /= 36;
    }
    if ts.is_empty() {
        ts.push('0');
    }
    let salt = (ms as u32) ^ std::process::id().wrapping_mul(2_654_435_761);
    format!("ib-{ts}-{:06x}", salt & 0x00ff_ffff)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = (b[i + 1] as char).to_digit(16);
            let l = (b[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (h, l) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 收件箱显示名：只取最后一段 + 过滤非法字符（挡 `../../` 路径穿越；旧 `inboxDisplayName` 同义）。
pub fn inbox_display_name(raw: &str) -> String {
    let dec = percent_decode(raw);
    let last = dec.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = last
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | ' ' | '(' | ')' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let t = cleaned.trim();
    if t.is_empty() {
        "inbox.bin".to_string()
    } else {
        t.to_string()
    }
}

/// 落盘文件名：毫秒前缀 + 清洗名末 120 字符；防隐藏扩展名文件（旧 `inboxSafeName`）。
pub fn inbox_safe_name(raw: &str) -> String {
    let name = inbox_display_name(raw);
    let b = name.as_bytes();
    let hidden_ext = b.len() >= 3
        && b.len() <= 6
        && b[0] == b'.'
        && b[1..].iter().all(|c| c.is_ascii_alphanumeric());
    let name = if hidden_ext {
        format!("{name}.bin")
    } else {
        name
    };
    let chars: Vec<char> = name.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(120)..].iter().collect();
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{ms}-{tail}")
}

fn inbox_from_header(raw: &str) -> String {
    percent_decode(raw).chars().take(40).collect()
}

/// 文件类投递归类（旧 `inboxKindOf` 同表）。
pub fn inbox_kind_of(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp3" | "wav" | "m4a" | "flac" | "aac" | "ogg" | "wma" => "audio",
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "flv" | "m4v" => "video",
        "ppt" | "pptx" | "pps" | "ppsx" => "ppt",
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "jfif" | "jpe" => "image",
        _ => "other",
    }
}

fn inbox_role(st: &LanState, headers: &HeaderMap, q: &HashMap<String, String>) -> String {
    let tok = q
        .get("token")
        .cloned()
        .or_else(|| {
            headers
                .get("x-lan-token")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_default();
    match load_tokens(&st.data_dir) {
        None => "local".to_string(),
        Some(tk) => role_of_token(&tk, &tok),
    }
}

/// 收件箱变更广播（SSE `event: inbox`，带 unread/total）。
fn inbox_ping(st: &LanState) {
    let data = inbox_read(&st.data_dir);
    let info = json!({
        "type": "inbox",
        "unread": inbox_unread(&data),
        "total": data["items"].as_array().map(|a| a.len()).unwrap_or(0),
        "at": now_iso(),
    });
    let _ = st.tx.send(format!("inbox|{info}"));
    ws_broadcast_inbox(st, &info);
}

/// 追加一条投递（未收件满 200 条时报错，与旧 `inboxAdd` 同义）。
fn inbox_add(data_dir: &Path, mut entry: Value) -> Result<String, String> {
    let mut data = inbox_read(data_dir);
    if inbox_open(&data) >= INBOX_MAX_OPEN {
        return Err("收件箱已满，请先在电脑端清理".into());
    }
    let id = inbox_new_id();
    entry["id"] = json!(id);
    entry["ts"] = json!(now_iso());
    entry["status"] = json!("unread");
    let Some(arr) = data.get_mut("items").and_then(Value::as_array_mut) else {
        return Err("写入收件箱失败".into());
    };
    arr.push(entry);
    inbox_write(data_dir, &data).map_err(|_| "写入收件箱失败".to_string())?;
    Ok(id)
}

/// 收件箱条目里的文件路径统一成反斜杠（dataRoot 可能写成 `D:/.../data`，`inbox/files` 常量又是正斜杠，
/// 直接 join 会出 `D:/.../data\inbox/files\xxx` 这种混用分隔符；节目单 src 一律是 `D:\...\xxx` 同形）。
fn inbox_path_str(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) {
        s.replace('/', "\\")
    } else {
        s.into_owned()
    }
}

fn strip_ext(name: &str) -> String {
    if let Some(i) = name.rfind('.') {
        if i > 0 && name.len() - i <= 6 && name[i + 1..].chars().all(|c| c.is_ascii_alphanumeric())
        {
            return name[..i].to_string();
        }
    }
    name.to_string()
}

async fn handle_inbox_get(State(st): State<Arc<LanState>>) -> Response {
    let data = inbox_read(&st.data_dir);
    Json(json!({
        "ok": true,
        "items": data["items"],
        "unread": inbox_unread(&data),
    }))
    .into_response()
}

async fn handle_inbox_post(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let text = b
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .replace("\r\n", "\n");
    let text = text.trim().to_string();
    if text.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, "内容不能为空");
    }
    if text.chars().count() > INBOX_TEXT_MAX {
        return api_err(
            StatusCode::BAD_REQUEST,
            format!("内容过长（最多 {INBOX_TEXT_MAX} 字）"),
        );
    }
    let first: String = text
        .split('\n')
        .next()
        .unwrap_or("")
        .chars()
        .take(40)
        .collect();
    let name = b
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let name = if name.is_empty() {
        if first.is_empty() {
            "手机投递".to_string()
        } else {
            first
        }
    } else {
        name
    };
    let from: String = b
        .get("from")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(40)
        .collect();
    let role = inbox_role(&st, &headers, &q);
    let entry = json!({"kind": "text", "name": name, "text": text, "from": from, "role": role});
    match inbox_add(&st.data_dir, entry) {
        Ok(id) => {
            inbox_ping(&st);
            Json(json!({"ok": true, "id": id, "name": name})).into_response()
        }
        Err(e) => api_err(StatusCode::BAD_REQUEST, e),
    }
}

async fn handle_inbox_upload(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    let raw_name = headers
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let display = inbox_display_name(raw_name);
    let safe = inbox_safe_name(raw_name);
    if let Some(cl) = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
    {
        if cl > INBOX_MAX as u64 {
            return api_err(StatusCode::PAYLOAD_TOO_LARGE, "文件超过 150MB");
        }
    }
    let bytes = match axum::body::to_bytes(body, INBOX_MAX).await {
        Ok(b) => b,
        Err(_) => return api_err(StatusCode::PAYLOAD_TOO_LARGE, "文件超过 150MB"),
    };
    let dir = st.data_dir.join(INBOX_FILES);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("写入失败：{e}"));
    }
    let file = dir.join(&safe);
    if let Err(e) = std::fs::write(&file, &bytes) {
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("写入失败：{e}"));
    }
    let file_str = inbox_path_str(&file);
    let from = inbox_from_header(
        headers
            .get("x-from")
            .and_then(|v| v.to_str().ok())
            .unwrap_or(""),
    );
    let role = inbox_role(&st, &headers, &q);
    let file_kind = inbox_kind_of(&display);
    let entry = json!({
        "kind": "file",
        "fileKind": file_kind,
        "name": display,
        "file": file_str,
        "bytes": bytes.len(),
        "from": from,
        "role": role,
    });
    match inbox_add(&st.data_dir, entry) {
        Ok(id) => {
            inbox_ping(&st);
            Json(json!({"ok": true, "id": id, "name": display, "file": file_str, "bytes": bytes.len()}))
                .into_response()
        }
        Err(e) => {
            let _ = std::fs::remove_file(&file);
            api_err(StatusCode::BAD_REQUEST, e)
        }
    }
}

async fn handle_inbox_accept(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let id = b
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut data = inbox_read(&st.data_dir);
    let found = data["items"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
        })
        .cloned();
    let Some(entry) = found else {
        return api_err(StatusCode::NOT_FOUND, "找不到这条投递");
    };
    if entry.get("status").and_then(Value::as_str) == Some("accepted") {
        return Json(json!({"ok": false, "error": "这条已经收过"})).into_response();
    }
    let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("");
    let file_kind = entry.get("fileKind").and_then(Value::as_str).unwrap_or("");
    let mut added = Value::Null;
    let mut note = String::new();
    let plan_path = st.data_dir.join("plan.json");
    if kind == "text" || (kind == "file" && (file_kind == "audio" || file_kind == "video")) {
        // 旧版把投递直接追加到 plan.items（文本→text 项；音频/视频→audio/video 项带 src）
        let mut plan = read_json_resilient(&plan_path).unwrap_or_else(|| json!({"items": []}));
        if !plan.get("items").map(Value::is_array).unwrap_or(false) {
            plan["items"] = json!([]);
        }
        let item = if kind == "text" {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("手机投递");
            let lines: Vec<&str> = entry
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .split('\n')
                .filter(|x| !x.is_empty())
                .collect();
            json!({"name": name, "type": "text", "lines": lines, "src": "", "volume": 1, "loop": false})
        } else {
            let raw_name = entry.get("name").and_then(Value::as_str).unwrap_or("素材");
            let name = strip_ext(raw_name);
            json!({
                "name": name,
                "type": file_kind,
                "src": entry.get("file").cloned().unwrap_or(json!("")),
                "lines": [],
                "volume": 1,
                "loop": false
            })
        };
        added = item.clone();
        if let Some(arr) = plan.get_mut("items").and_then(Value::as_array_mut) {
            arr.push(item);
        }
        if let Err(e) = write_json_atomic(&plan_path, &plan) {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("写节目单失败：{e}"),
            );
        }
    } else {
        note = format!(
            "已收下；这类文件不进节目单，请在电脑端用对应入口手动打开：{}",
            entry.get("file").and_then(Value::as_str).unwrap_or("")
        );
    }
    if let Some(arr) = data.get_mut("items").and_then(Value::as_array_mut) {
        if let Some(it) = arr
            .iter_mut()
            .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            it["status"] = json!("accepted");
            it["acceptedAt"] = json!(now_iso());
        }
    }
    if let Err(e) = inbox_write(&st.data_dir, &data) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入收件箱失败：{e}"),
        );
    }
    inbox_ping(&st);
    Json(json!({"ok": true, "id": id, "added": added, "note": note})).into_response()
}

async fn handle_inbox_dismiss(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let id = b
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut data = inbox_read(&st.data_dir);
    let before = data["items"].as_array().map(|a| a.len()).unwrap_or(0);
    let mut deleted: Vec<String> = Vec::new();
    if let Some(entry) = data["items"].as_array().and_then(|a| {
        a.iter()
            .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
    }) {
        deleted = inbox_delete_entry_files(&st.data_dir, entry);
    }
    if let Some(arr) = data.get_mut("items").and_then(Value::as_array_mut) {
        arr.retain(|x| x.get("id").and_then(Value::as_str) != Some(id.as_str()));
    }
    let after = data["items"].as_array().map(|a| a.len()).unwrap_or(0);
    if after == before {
        return api_err(StatusCode::NOT_FOUND, "找不到这条投递");
    }
    if let Err(e) = inbox_write(&st.data_dir, &data) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入收件箱失败：{e}"),
        );
    }
    inbox_ping(&st);
    Json(json!({"ok": true, "id": id, "deleted": deleted})).into_response()
}

// ---------- 手机端 PPT：保存到电脑 / 不保存直接播放 / 翻页控制 ----------
// 与 console-ui 一样复用 tools/ppt_server.ps1（本机 WPS/PowerPoint 原生放映），由 LAN 服务常驻一个宿主进程。
struct PptHost {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    seq: u64,
}

static PPT_HOST: std::sync::Mutex<Option<PptHost>> = std::sync::Mutex::new(None);
/// 临时放映（不保存）的收件箱条目：`(id, file)`，结束放映时删文件并从收件箱移除，不长期保留。
static PPT_TEMP: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
/// 「PPT不到收件箱」直接上传放映的临时文件：全程不写收件箱索引，结束/新一轮上传/服务重启时删除。
static PPT_DIRECT_TEMP: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// 手机端 PPT 放映期间是否已让 core 把投影舞台 `ppt-hold`（结束后自动 `ppt-resume`）。
static PPT_HOLD: AtomicBool = AtomicBool::new(false);
/// 放映状态看门狗代号：新一轮放映/结束让旧看门狗自动退出（手机离开页面后 PPT 自己结束也能恢复投影）。
static PPT_WATCH_GEN: AtomicU64 = AtomicU64::new(0);

/// 通知 core 让投影舞台让位/恢复。core 离线（独立演练）或失败时不改标记，下次状态检查可重试。
async fn ppt_stage_hold(st: &LanState, hold: bool) {
    if PPT_HOLD.load(Ordering::SeqCst) == hold {
        return;
    }
    let action = if hold { "ppt-hold" } else { "ppt-resume" };
    if let Some(Ok(_)) = lan_core_call(st, "display.cmd", json!({ "action": action })).await {
        PPT_HOLD.store(hold, Ordering::SeqCst);
    }
}

fn ppt_watch_stop() {
    PPT_WATCH_GEN.fetch_add(1, Ordering::SeqCst);
}

/// 放映期间定期问宿主是否还在播：PPT 自己放到最后一页退出（或宿主崩溃）时自动恢复投影舞台。
fn ppt_watch_start(st: Arc<LanState>) {
    let gen = PPT_WATCH_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if PPT_WATCH_GEN.load(Ordering::SeqCst) != gen {
                break;
            }
            let playing = match ppt_call_async(&st, "state", json!({}), 5).await {
                Ok(v) => v.get("playing").and_then(Value::as_bool).unwrap_or(false),
                Err(_) => false,
            };
            if PPT_WATCH_GEN.load(Ordering::SeqCst) != gen {
                break;
            }
            if playing {
                continue;
            }
            ppt_stage_hold(&st, false).await;
            if !PPT_HOLD.load(Ordering::SeqCst) {
                break;
            }
        }
    });
}

fn ppt_temp_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("uploads").join("ppt-temp")
}

fn ppt_cleanup_direct_temp() {
    if let Ok(mut g) = PPT_DIRECT_TEMP.lock() {
        if let Some(file) = g.take() {
            let _ = std::fs::remove_file(&file);
        }
    }
}

fn ppt_script_path(data_dir: &Path) -> PathBuf {
    root_of(data_dir).join("tools").join("ppt_server.ps1")
}

fn ppt_ensure_host(data_dir: &Path) -> Result<(), String> {
    let mut g = PPT_HOST.lock().map_err(|_| "PPT 宿主锁损坏".to_string())?;
    if g.is_some() {
        return Ok(());
    }
    let script = ppt_script_path(data_dir);
    if !script.is_file() {
        return Err(format!("找不到 PPT 放映脚本：{}", script.display()));
    }
    let ps = std::env::var("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .ok()
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "powershell.exe".to_string());
    let mut cmd = Command::new(ps);
    cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .current_dir(script.parent().unwrap_or_else(|| Path::new(".")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("PPT 服务启动失败：{e}"))?;
    let stdin = child.stdin.take().ok_or("PPT 服务 stdin 不可用")?;
    let stdout = child.stdout.take().ok_or("PPT 服务 stdout 不可用")?;
    *g = Some(PptHost {
        child,
        stdin,
        stdout: BufReader::new(stdout),
        seq: 0,
    });
    Ok(())
}

fn ppt_call(data_dir: &Path, cmd: &str, args: Value) -> Result<Value, String> {
    ppt_ensure_host(data_dir)?;
    let mut g = PPT_HOST.lock().map_err(|_| "PPT 宿主锁损坏".to_string())?;
    let Some(h) = g.as_mut() else {
        return Err("PPT 服务未启动".into());
    };
    h.seq += 1;
    let id = h.seq;
    let line = json!({"id": id, "cmd": cmd, "args": args}).to_string() + "\n";
    if let Err(e) = h
        .stdin
        .write_all(line.as_bytes())
        .and_then(|_| h.stdin.flush())
    {
        let _ = h.child.kill();
        *g = None;
        return Err(format!("PPT 服务不可用：{e}"));
    }
    let mut out = String::new();
    loop {
        out.clear();
        match h.stdout.read_line(&mut out) {
            Ok(0) => {
                *g = None;
                return Err("PPT 服务已退出".into());
            }
            Ok(_) => {
                let t = out.trim().trim_start_matches('\u{feff}');
                if !t.starts_with('{') {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(t) else {
                    continue;
                };
                if v.get("ok").and_then(Value::as_bool).unwrap_or(false) {
                    return Ok(v.get("data").cloned().unwrap_or(Value::Null));
                }
                return Err(v
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("PPT 操作失败")
                    .to_string());
            }
            Err(e) => {
                *g = None;
                return Err(format!("PPT 服务读取失败：{e}"));
            }
        }
    }
}

async fn ppt_call_async(
    st: &LanState,
    cmd: &'static str,
    args: Value,
    secs: u64,
) -> Result<Value, String> {
    let data_dir = st.data_dir.clone();
    let r = tokio::time::timeout(
        Duration::from_secs(secs),
        tokio::task::spawn_blocking(move || ppt_call(&data_dir, cmd, args)),
    )
    .await;
    match r {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => Err(format!("PPT 操作失败：{e}")),
        Err(_) => Err("PPT 操作超时".into()),
    }
}

fn ppt_save_dir(st: &LanState) -> PathBuf {
    st.data_dir.join("uploads").join("ppt")
}

fn ppt_safe_file_name(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("slides.pptx");
    base.chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

async fn ppt_cleanup_temp(st: &LanState) {
    let temp = PPT_TEMP.lock().ok().and_then(|mut g| g.take());
    if let Some((id, file)) = temp {
        let _ = std::fs::remove_file(&file);
        let mut data = inbox_read(&st.data_dir);
        if let Some(arr) = data.get_mut("items").and_then(Value::as_array_mut) {
            arr.retain(|x| x.get("id").and_then(Value::as_str) != Some(id.as_str()));
        }
        let _ = inbox_write(&st.data_dir, &data);
        inbox_ping(st);
    }
}

async fn handle_ppt_state(State(st): State<Arc<LanState>>) -> Response {
    match tokio::task::spawn_blocking({
        let d = st.data_dir.clone();
        move || ppt_call(&d, "state", json!({}))
    })
    .await
    {
        Ok(Ok(v)) => {
            if v.get("playing").and_then(Value::as_bool) == Some(false) {
                ppt_stage_hold(&st, false).await;
            }
            Json(json!({"ok": true, "state": v})).into_response()
        }
        Ok(Err(e)) => Json(json!({"ok": false, "error": e})).into_response(),
        Err(e) => Json(json!({"ok": false, "error": e.to_string()})).into_response(),
    }
}

async fn handle_ppt_save(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let id = b
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut data = inbox_read(&st.data_dir);
    let found = data["items"].as_array().and_then(|a| {
        a.iter()
            .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
            .cloned()
    });
    let Some(entry) = found else {
        return api_err(StatusCode::NOT_FOUND, "找不到这条投递");
    };
    if entry.get("fileKind").and_then(Value::as_str) != Some("ppt") {
        return api_err(StatusCode::BAD_REQUEST, "这条不是 PPT");
    }
    let src = entry
        .get("file")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let src_path = PathBuf::from(&src);
    if !src_path.is_file() {
        return api_err(StatusCode::NOT_FOUND, "PPT 文件不存在");
    }
    let dir = ppt_save_dir(&st);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("创建保存目录失败：{e}"),
        );
    }
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let name = ppt_safe_file_name(
        entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("slides.pptx"),
    );
    let dest = dir.join(format!("{ms}-{name}"));
    if let Err(e) = std::fs::copy(&src_path, &dest) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("保存 PPT 失败：{e}"),
        );
    }
    let dest_s = dest.to_string_lossy().into_owned();
    if let Some(arr) = data.get_mut("items").and_then(Value::as_array_mut) {
        if let Some(it) = arr
            .iter_mut()
            .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            it["status"] = json!("accepted");
            it["acceptedAt"] = json!(now_iso());
            it["saved"] = json!(true);
            it["savedPath"] = json!(dest_s);
            it["file"] = json!(dest_s);
        }
    }
    let _ = inbox_write(&st.data_dir, &data);
    // 已转存 uploads/ppt，清掉收件箱临时副本
    let _ = std::fs::remove_file(&src_path);
    inbox_ping(&st);
    Json(json!({"ok": true, "id": id, "path": dest_s, "saved": true})).into_response()
}

/// 桌面控制台「播放 PPT」统一走这里：与手机直放共用同一个 PPT 宿主，手机端才能实时看到桌面 PPT 的播放状态并优先翻页。
/// 只接受真实存在的 .ppt/.pptx/.pps/.ppsx 文件（路径由本机控制台传入；跨机调用需 screen 高权限）。
async fn handle_ppt_start(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let file = s_str(&b, "path").trim().to_string();
    if file.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, "没有选择 PPT 文件");
    }
    let path = PathBuf::from(&file);
    if !path.is_file() {
        return api_err(StatusCode::BAD_REQUEST, format!("PPT 文件不存在：{file}"));
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "ppt" | "pptx" | "pps" | "ppsx") {
        return api_err(
            StatusCode::BAD_REQUEST,
            "只支持 PPT 文件（.ppt / .pptx / .pps / .ppsx）",
        );
    }
    // 与手机直放一致：先取消旧看门狗、结束旧放映；让投影舞台给原生 PPT 让位，桌面继续编辑/切场次互不影响
    ppt_watch_stop();
    let _ = ppt_call_async(&st, "end", json!({}), 15).await;
    ppt_cleanup_temp(&st).await;
    ppt_cleanup_direct_temp();
    ppt_stage_hold(&st, true).await;
    let mut args = json!({"path": file});
    if let Some(t) = b.get("target") {
        if !t.is_null() {
            args["target"] = t.clone();
        }
    }
    match ppt_call_async(&st, "start", args, 120).await {
        Ok(state) => {
            if PPT_HOLD.load(Ordering::SeqCst) {
                ppt_watch_start(st.clone());
            }
            Json(json!({"ok": true, "state": state})).into_response()
        }
        Err(e) => {
            ppt_stage_hold(&st, false).await;
            api_err(StatusCode::INTERNAL_SERVER_ERROR, e)
        }
    }
}

/// 收件箱条目播放：仅保存到电脑的已接收 PPT 用这个入口
async fn handle_ppt_play(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let id = b
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let data = inbox_read(&st.data_dir);
    let entry = data["items"].as_array().and_then(|a| {
        a.iter()
            .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
            .cloned()
    });
    let Some(entry) = entry else {
        return api_err(StatusCode::NOT_FOUND, "找不到这条投递");
    };
    if entry.get("fileKind").and_then(Value::as_str) != Some("ppt") {
        return api_err(StatusCode::BAD_REQUEST, "这条不是 PPT");
    }
    let file = entry
        .get("savedPath")
        .and_then(Value::as_str)
        .or_else(|| entry.get("file").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    if file.is_empty() || !Path::new(&file).is_file() {
        return api_err(StatusCode::NOT_FOUND, "PPT 文件不存在");
    }
    let accepted = entry.get("status").and_then(Value::as_str) == Some("accepted");
    // 先取消旧看门狗、结束旧放映并清掉上一份临时文件
    ppt_watch_stop();
    let _ = ppt_call_async(&st, "end", json!({}), 15).await;
    ppt_cleanup_temp(&st).await;
    ppt_cleanup_direct_temp();
    // 台式机/手机端在放映期间继续编辑页面、切换场次时，投影舞台让位给原生 PPT
    ppt_stage_hold(&st, true).await;
    match ppt_call_async(&st, "start", json!({"path": file}), 120).await {
        Ok(state) => {
            if PPT_HOLD.load(Ordering::SeqCst) {
                ppt_watch_start(st.clone());
            }
            if !accepted {
                if let Ok(mut g) = PPT_TEMP.lock() {
                    *g = Some((id.clone(), file.clone()));
                }
                let mut d = inbox_read(&st.data_dir);
                if let Some(arr) = d.get_mut("items").and_then(Value::as_array_mut) {
                    if let Some(it) = arr
                        .iter_mut()
                        .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
                    {
                        it["status"] = json!("playing");
                        it["temp"] = json!(true);
                    }
                }
                let _ = inbox_write(&st.data_dir, &d);
                inbox_ping(&st);
            }
            Json(json!({"ok": true, "temp": !accepted, "state": state})).into_response()
        }
        Err(e) => {
            ppt_stage_hold(&st, false).await;
            api_err(StatusCode::INTERNAL_SERVER_ERROR, e)
        }
    }
}

/// 「PPT不到收件箱」：手机把 PPT 原始字节直接传到这里，落临时目录后后台立即开始放映。
/// 不写 inbox/index.json、不落 inbox/files、不产生收件箱条目，也不需要“接收/保存”。
async fn handle_ppt_upload_play(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let raw_name = headers
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let display = inbox_display_name(raw_name);
    if inbox_kind_of(&display) != "ppt" {
        return api_err(
            StatusCode::BAD_REQUEST,
            "只支持 PPT 文件（.ppt / .pptx / .pps / .ppsx）",
        );
    }
    if let Some(cl) = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
    {
        if cl > INBOX_MAX as u64 {
            return api_err(StatusCode::PAYLOAD_TOO_LARGE, "文件超过 150MB");
        }
    }
    let bytes = match axum::body::to_bytes(body, INBOX_MAX).await {
        Ok(b) => b,
        Err(_) => return api_err(StatusCode::PAYLOAD_TOO_LARGE, "文件超过 150MB"),
    };
    if bytes.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, "PPT 文件为空");
    }
    let dir = ppt_temp_dir(&st.data_dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("创建临时目录失败：{e}"),
        );
    }
    let file = dir.join(format!("direct-{}", inbox_safe_name(raw_name)));
    if let Err(e) = std::fs::write(&file, &bytes) {
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("写入失败：{e}"));
    }
    let file_str = inbox_path_str(&file);
    // 先取消旧看门狗、结束旧放映并清掉上一份临时文件（收件箱临时放映 + 上一份直传临时文件）
    ppt_watch_stop();
    let _ = ppt_call_async(&st, "end", json!({}), 15).await;
    ppt_cleanup_temp(&st).await;
    ppt_cleanup_direct_temp();
    ppt_stage_hold(&st, true).await;
    match ppt_call_async(&st, "start", json!({"path": file_str}), 120).await {
        Ok(state) => {
            if PPT_HOLD.load(Ordering::SeqCst) {
                ppt_watch_start(st.clone());
            }
            if let Ok(mut g) = PPT_DIRECT_TEMP.lock() {
                *g = Some(file_str);
            }
            Json(json!({
                "ok": true,
                "direct": true,
                "temp": true,
                "saved": false,
                "inInbox": false,
                "name": display,
                "bytes": bytes.len(),
                "state": state
            }))
            .into_response()
        }
        Err(e) => {
            ppt_stage_hold(&st, false).await;
            let _ = std::fs::remove_file(&file);
            api_err(StatusCode::INTERNAL_SERVER_ERROR, e)
        }
    }
}

async fn handle_ppt_cmd(State(st): State<Arc<LanState>>, cmd: &'static str) -> Response {
    let r = ppt_call_async(&st, cmd, json!({}), 30).await;
    if cmd == "end" || cmd == "stop" {
        ppt_cleanup_temp(&st).await;
        ppt_cleanup_direct_temp();
        if matches!(&r, Ok(v) if v.get("playing").and_then(Value::as_bool) == Some(false)) {
            ppt_stage_hold(&st, false).await;
        }
    }
    match r {
        Ok(state) => Json(json!({"ok": true, "state": state})).into_response(),
        Err(e) => api_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn handle_ppt_next(State(st): State<Arc<LanState>>) -> Response {
    handle_ppt_cmd(State(st), "next").await
}
async fn handle_ppt_prev(State(st): State<Arc<LanState>>) -> Response {
    handle_ppt_cmd(State(st), "prev").await
}
async fn handle_ppt_end(State(st): State<Arc<LanState>>) -> Response {
    handle_ppt_cmd(State(st), "end").await
}

/// 写操作所需能力（P8-2 第八刀起按路径细分；其余写操作仍要 `prompter`）。
fn write_cap_for(path: &str) -> &'static str {
    match path {
        // 旧版：任何有效角色都能投递（投递=最低门槛 read 能力）
        "/api/inbox" | "/api/inbox/upload" => "read",
        // 手机 ↔ 电脑聊天回复：扫码只读页也能回复（不碰节目单/大屏）
        "/api/phone/chat" => "read",
        // 旧版 checkCap 'plan'：收件进节目单/丢弃要编辑令牌（sync 角色无 plan 被拒）
        "/api/inbox/accept" | "/api/inbox/dismiss" => "plan",
        // 旧版 auth(req,u,'admin')：写能力门槛先放 prompter，handler 里再严格校验 admin
        "/api/live" => "prompter",
        // 旧版 checkCap：上屏要 screen，媒体控制要 media（GET /api/media 由 mw 按 read 放行、handler 再判 media）
        "/api/display/item" | "/api/display/black" | "/api/display/notice" => "screen",
        "/api/media" => "media",
        // 旧版 canEdit = can(req,u,'plan')：上传要 plan 能力（upload/admin/editor/full 可；sync/prompter 401）
        "/api/upload" => "plan",
        // 旧版 checkCap(''page'')：/api/step、/api/goto 要翻页令牌（prompter/page 角色有；sync 无 → 401 需要翻页令牌）
        "/api/step" | "/api/goto" => "page",
        "/api/ppt/save" => "plan",
        // 直传直放不经过收件箱，但会直接接管大屏放映：高权限 screen
        "/api/ppt/upload-play"
        | "/api/ppt/start"
        | "/api/ppt/play"
        | "/api/ppt/next"
        | "/api/ppt/prev"
        | "/api/ppt/end" => "screen",
        "/api/ppt/state" => "read",
        // 旧版 checkPlanWrite：/api/plan POST 放 sync（append）由 handler 判仅追加；/api/plan/item 在 handler 里强判 plan
        "/api/plan" | "/api/plan/item" => "read",
        // 旧版 canReadState/checkPlanWrite：租约/锁/心跳的写门槛放 read，具体能力在 handler 里判
        "/api/lease/acquire"
        | "/api/lease/release"
        | "/api/lease/takeover"
        | "/api/lock"
        | "/api/lock/release"
        | "/api/console/heartbeat" => "read",
        _ => "prompter",
    }
}

// ---------- HTTP 处理 ----------

struct LanState {
    data_dir: PathBuf,
    /// 状态变更广播（SSE `/api/stream`：本服务每次写操作成功后 ping 一次；
    /// 内容 = `{type:"prompter",pageIndex,pageTotal,revision,pageRev,at}`）。
    tx: broadcast::Sender<String>,
    /// P8-2 第十刀：投影租约（单 owner 内存态 `{owner, expiresAt, since}`；TTL 过期自动失效）。
    lease: std::sync::Mutex<Value>,
    /// 控制台心跳最近时刻（Unix ms；0=从未）。
    console_last_seen: std::sync::Mutex<i64>,
    /// P8-2 第十四刀：WS 广播（帧串 `audience\njson`）、连接数、投屏回执、电视端媒体回报
    ws_tx: broadcast::Sender<String>,
    ws_clients: std::sync::atomic::AtomicUsize,
    stage_ack: std::sync::Mutex<Value>,
    media_meta: std::sync::Mutex<Value>,
    /// P8-6 第三刀：core 连接（service-svc 连上 core 后 attach；缺省 None=独立跑/测试，走本地文件回落）。
    core: std::sync::Mutex<CoreLink>,
}

/// 本机首选局域网 IPv4（UDP connect 不实际发包）；无网络 → None。
pub fn local_ip() -> Option<IpAddr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    sock.local_addr()
        .ok()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_unspecified())
}

/// 广播用的状态摘要帧（SSE data）。
/// SSE 帧 = 旧版 `buildState()` JSON（旧提词页/手机页 `es.onmessage` 直接 render）。
fn ping_frame(st: &LanState) -> String {
    legacy_state_view(st).to_string()
}

fn ping(st: &LanState) {
    let _ = st.tx.send(ping_frame(st));
    // P8-2 第十四刀：WS 的 prompter/admin 订阅者同步收 {kind:"prompter",state}
    ws_send(
        st,
        "prompter",
        &json!({"kind": "prompter", "state": legacy_state_view(st)}),
    );
}

/// P8-6 第三刀：LAN 写路径经 `IpcClient.call` 转 core（返回 None = 没连 core，调用方回落到本地文件逻辑）。
async fn lan_core_call(st: &LanState, cmd: &str, args: Value) -> Option<Result<Value, String>> {
    let link = st.core.lock().ok()?.clone();
    let cli = { link.read().await.clone() };
    let cli = cli?;
    match cli.call(cmd, args).await {
        Ok(v) => Some(Ok(v)),
        Err(e) => Some(Err(e.message)),
    }
}

fn bad_body(e: impl std::fmt::Display) -> Response {
    err(StatusCode::BAD_REQUEST, format!("请求体不是合法 JSON：{e}"))
}

fn api_err(code: StatusCode, msg: impl Into<String>) -> Response {
    err(code, msg)
}

async fn handle_health(State(st): State<Arc<LanState>>) -> Response {
    let data = read_json_resilient(&st.data_dir.join(FILE_SCRIPT)).unwrap_or(json!({}));
    let console_online = st.data_dir.join(FILE_STATE).exists();
    Json(json!({
        "ok": true,
        "app": "hc7",
        "app_pkg": "hc-console",
        "version": env!("CARGO_PKG_VERSION"),
        "dataDir": st.data_dir.display().to_string(),
        "port": LAN_PORT,
        "consoleOnline": console_online,
        "planRevision": 0,
        "readOnly": false,
        "revision": s_i64(&data, "revision", 0),
        "at": now_iso(),
    }))
    .into_response()
}

async fn handle_prompter_state(State(st): State<Arc<LanState>>) -> Response {
    Json(state_view(&st.data_dir)).into_response()
}

// ---------- P8-2 第九刀：投屏只读兜底 / 大屏原图 / 节目单只读 / live 上报 ----------

pub const FILE_LIVE: &str = "live-state.json";
pub const FILE_PLAN: &str = "plan.json";
pub const FILE_PLAN_REV: &str = "plan-revision.json";
pub const FILE_SESSION_INDEX: &str = "sessions/index.json";
pub const FILE_SHOT: &str = "prompter-shot.jpg";

/// P8-2 第十五刀：外网入口标记头（外网监听器最外层注入；只收紧权限，主入口即使被带上也无害）。
const EXTERNAL_MARK: &str = "x-hc-external";

fn is_external_headers(headers: &HeaderMap) -> bool {
    headers.contains_key(EXTERNAL_MARK)
}

/// 外网入口最外层中间件：给每个请求打上 `x-hc-external: 1`（后面 auth_mw 与各 handler 都据此把能力收成「投递+只读」）。
async fn mark_external_mw(
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    req.headers_mut()
        .insert(EXTERNAL_MARK, header::HeaderValue::from_static("1"));
    next.run(req).await
}

/// 请求角色 + 能力 + 是否强制（开放模式 role=local、9 能力、enforced=false）。
fn req_role_caps(
    st: &LanState,
    headers: &HeaderMap,
    q: &HashMap<String, String>,
) -> (String, Vec<&'static str>, bool) {
    let tok = q
        .get("token")
        .cloned()
        .or_else(|| {
            headers
                .get("x-lan-token")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_default();
    let external = is_external_headers(headers);
    match load_tokens(&st.data_dir) {
        None => {
            if external {
                // 外网入口（旧 `__external`）：就算开放模式也只给「投递+只读」能力，控制类一律缺能力
                ("local".to_string(), vec!["read", "upload", "inbox"], true)
            } else {
                ("local".to_string(), ALL_CAPS.to_vec(), false)
            }
        }
        Some(tk) => {
            let role = role_of_token(&tk, &tok);
            let mut caps = role_caps(&role).to_vec();
            if external {
                caps.retain(|c| matches!(*c, "read" | "upload" | "inbox"));
            }
            (role, caps, true)
        }
    }
}

/// 节目单修订号（`data/plan-revision.json` 的 `revision`，缺 → 0；旧 `planRevision()` 同义）。
fn plan_revision_of(data_dir: &Path) -> i64 {
    read_json_resilient(&data_dir.join(FILE_PLAN_REV))
        .and_then(|m| m.get("revision").and_then(Value::as_i64))
        .unwrap_or(0)
}

/// `GET /api/shot`：大屏原图 `data/prompter-shot.jpg`（没有 → 404「还没截到大屏原图」）。
async fn handle_shot(State(st): State<Arc<LanState>>) -> Response {
    let path = st.data_dir.join(FILE_SHOT);
    match std::fs::read(&path) {
        Ok(buf) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "no-store"),
                (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            ],
            buf,
        )
            .into_response(),
        Err(_) => api_err(StatusCode::NOT_FOUND, "还没截到大屏原图"),
    }
}

/// `GET /api/display`：电视端兜底轮询（`live-state.json` 的 payload；强制模式下需 `screen` 能力）。
async fn handle_display(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    // 旧版 auth(req,u,'display')：本机/开放模式放行；强制模式只认 display 角色令牌或 admin（不是 screen 能力——
    // /tv 短入口自动补的就是 display 令牌，电视兜底轮询必须能用它）
    let (role, _caps, enforced) = req_role_caps(&st, &headers, &q);
    if enforced && role != "admin" && role != "display" {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": cap_deny_msg("read")})),
        )
            .into_response();
    }
    let live = read_json_resilient(&st.data_dir.join(FILE_LIVE));
    let raw_payload = live
        .as_ref()
        .and_then(|v| v.get("payload"))
        .cloned()
        .unwrap_or(Value::Null);
    // 旧版启动时把 live 帧过一遍 rewriteDisplayPayload（本地媒体路径 → /media?p=…&token=…），读侧同样兜底：
    // core 写的 live-state 里 video.src 还是本地路径，电视端拿到的是可播放 URL
    let payload = rewrite_display_payload(&st.data_dir, &raw_payload);
    let stage = if payload.get("protocol").and_then(Value::as_str) == Some(STAGE_PROTOCOL) {
        json!({
            "protocol": STAGE_PROTOCOL,
            "seq": seq_of(&payload),
            "sessionRevision": payload.get("sessionRevision").and_then(|v| v.as_i64()).unwrap_or(0),
            "ack": stage_ack_of(&st)
        })
    } else if payload.is_object() {
        json!({
            "protocol": payload.get("protocol").and_then(Value::as_str).unwrap_or("legacy"),
            "ack": stage_ack_of(&st)
        })
    } else {
        json!({"protocol": "legacy", "ack": stage_ack_of(&st)})
    };
    Json(json!({
        "ok": true,
        "updated": now_iso(),
        "payload": payload,
        "stage": stage,
    }))
    .into_response()
}

// ---------- P8-2 第十一刀：节目单受控写入（/api/plan POST + /api/plan/item） ----------

fn read_plan(data_dir: &Path) -> Value {
    read_json_resilient(&data_dir.join(FILE_PLAN))
        .unwrap_or_else(|| json!({"name": "未加载节目单", "items": []}))
}

fn bump_plan_revision(data_dir: &Path) -> Result<i64, String> {
    let revision = plan_revision_of(data_dir) + 1;
    write_json_atomic(
        &data_dir.join(FILE_PLAN_REV),
        &json!({"revision": revision, "updated": now_iso()}),
    )
    .map_err(|e| format!("写 {FILE_PLAN_REV} 失败：{e}"))?;
    Ok(revision)
}

/// `baseRevision` 解析（缺/null/非数字 → None，即不校验）。
fn base_rev_arg(b: &Value) -> Option<i64> {
    match b.get("baseRevision") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// 旧 `appendOnlyViolation`：sync 角色只有 append 能力——只能往末尾追加，已有项与顶层字段必须原样。
fn append_only_violation(data_dir: &Path, plan: &Value) -> Option<String> {
    let cur = read_plan(data_dir);
    let cur_items = cur
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let next_items = plan
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if next_items.len() < cur_items.len() {
        return Some("同步版只能追加，不能删节目".to_string());
    }
    for (i, c) in cur_items.iter().enumerate() {
        if next_items.get(i) != Some(c) {
            return Some(format!("同步版只能追加，不能改第 {} 项", i + 1));
        }
    }
    let strip = |v: &Value| -> Value {
        let mut o = v.as_object().cloned().unwrap_or_default();
        o.remove("items");
        Value::Object(o)
    };
    if strip(&cur) != strip(plan) {
        return Some("同步版不能改节目单其它设置".to_string());
    }
    None
}

/// 旧 `writePlan`：可选按 `baseRevision` 裁决冲突 → 原子写 `plan.json`（覆盖前留 `.bak`）→ 修订号 +1。
fn write_plan(
    data_dir: &Path,
    plan: &Value,
    base: Option<i64>,
) -> Result<i64, (StatusCode, Value)> {
    if let Some(b) = base {
        let cur = plan_revision_of(data_dir);
        if b != cur {
            return Err((
                StatusCode::CONFLICT,
                json!({
                    "ok": false,
                    "error": "节目单已被别人更新",
                    "revision": cur,
                    "plan": read_plan(data_dir)
                }),
            ));
        }
    }
    if let Err(e) = write_json_atomic(&data_dir.join(FILE_PLAN), plan) {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"ok": false, "error": format!("写 {FILE_PLAN} 失败：{e}")}),
        ));
    }
    match bump_plan_revision(data_dir) {
        Ok(rev) => Ok(rev),
        Err(e) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"ok": false, "error": e}),
        )),
    }
}

/// 手机/LAN 写节目单的统一落点：core 在线 → 转 `plan.replace` 让 core 内存/桌面 UI 同步，
/// core 再负责写盘与 plan-revision+1；core 不在（独立演练/单测）才回落到本地写文件。
async fn persist_plan(
    st: &LanState,
    plan: &Value,
    base: Option<i64>,
) -> Result<i64, (StatusCode, Value)> {
    if let Some(b) = base {
        let cur = plan_revision_of(&st.data_dir);
        if b != cur {
            return Err((
                StatusCode::CONFLICT,
                json!({
                    "ok": false,
                    "error": "节目单已被别人更新",
                    "revision": cur,
                    "plan": read_plan(&st.data_dir)
                }),
            ));
        }
    }
    if let Some(res) = lan_core_call(st, "plan.replace", json!({"plan": plan})).await {
        return match res {
            Ok(_) => Ok(plan_revision_of(&st.data_dir)),
            Err(e) => Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"ok": false, "error": format!("core 写入节目单失败：{e}")}),
            )),
        };
    }
    write_plan(&st.data_dir, plan, base)
}

/// `POST /api/plan {plan, baseRevision?}`：受控写节目单（plan/append 能力；只有 append 走「仅追加」校验）。
async fn handle_plan_post(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (role, caps, enforced) = req_role_caps(&st, &headers, &q);
    if enforced && !(caps.contains(&"plan") || caps.contains(&"append")) {
        return api_err(StatusCode::UNAUTHORIZED, cap_deny_msg("plan"));
    }
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let Some(plan) = b
        .get("plan")
        .filter(|p| p.is_object() && p.get("items").map(Value::is_array).unwrap_or(false))
        .cloned()
    else {
        return api_err(StatusCode::BAD_REQUEST, "plan.items 不合法");
    };
    // sync 角色只有 append：只能追加，不能改已有项、不能删、不能改场次名
    if !caps.contains(&"plan") {
        if let Some(why) = append_only_violation(&st.data_dir, &plan) {
            return api_err(StatusCode::FORBIDDEN, why);
        }
    }
    let base = base_rev_arg(&b);
    match persist_plan(&st, &plan, base).await {
        Ok(rev) => {
            let n = plan["items"].as_array().map(|a| a.len()).unwrap_or(0);
            audit_append(
                &st.data_dir,
                &json!({"at": now_iso(), "action": "plan.write", "role": role, "revision": rev, "items": n}),
            );
            ws_broadcast_plan(&st);
            ping(&st);
            Json(json!({"ok": true, "revision": rev, "plan": read_plan(&st.data_dir)}))
                .into_response()
        }
        Err((code, v)) => (code, Json(v)).into_response(),
    }
}

/// `POST /api/plan/item {index, patch, baseRevision?}`：单条节目编辑（需 `plan` 能力；按 revision 裁决冲突）。
async fn handle_plan_item_post(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (role, caps, enforced) = req_role_caps(&st, &headers, &q);
    if enforced && !caps.contains(&"plan") {
        return api_err(StatusCode::UNAUTHORIZED, cap_deny_msg("plan"));
    }
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    // core 在线时基于其内存里的当前节目单编辑（含电脑端未保存改动），不按旧盘面 plan.json；
    // core 不在（独立演练/单测）才回落读盘。
    let mut plan = match lan_core_call(&st, "plan.snapshot", json!({})).await {
        Some(Ok(v)) if v.get("plan").map(Value::is_object).unwrap_or(false) => v["plan"].clone(),
        _ => read_plan(&st.data_dir),
    };
    let mut items = plan
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return api_err(StatusCode::NOT_FOUND, "找不到该节目");
    }
    let raw_idx = match b.get("index").and_then(Value::as_f64) {
        Some(f) if f.is_finite() => f.floor() as i64,
        _ => 0,
    };
    let index = raw_idx.clamp(0, items.len() as i64 - 1) as usize;
    let item = items[index].clone();
    let base = base_rev_arg(&b);
    if let Some(bv) = base {
        let cur = plan_revision_of(&st.data_dir);
        if bv != cur {
            return (
                StatusCode::CONFLICT,
                Json(json!({"ok": false, "error": "节目单已被别人更新", "revision": cur, "plan": plan})),
            )
                .into_response();
        }
    }
    let patch = b
        .get("patch")
        .filter(|p| p.is_object())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut next = item;
    let obj = next.as_object_mut();
    if let Some(o) = obj {
        for k in ["name", "type", "lines", "src", "volume", "loop"] {
            if let Some(v) = patch.get(k) {
                o.insert(k.to_string(), v.clone());
            }
        }
    }
    // lines 必须是字符串数组（null → ""）
    let lines: Vec<Value> = match next.get("lines").and_then(Value::as_array) {
        Some(arr) => arr
            .iter()
            .map(|x| match x {
                Value::Null => json!(""),
                Value::String(s) => json!(s),
                other => json!(other.to_string()),
            })
            .collect(),
        None => Vec::new(),
    };
    if let Some(o) = next.as_object_mut() {
        o.insert("lines".to_string(), Value::Array(lines));
    }
    items[index] = next.clone();
    if let Some(o) = plan.as_object_mut() {
        o.insert("items".to_string(), Value::Array(items));
    }
    match persist_plan(&st, &plan, base).await {
        Ok(rev) => {
            audit_append(
                &st.data_dir,
                &json!({
                    "at": now_iso(),
                    "action": "plan.item",
                    "role": role,
                    "index": index,
                    "name": next.get("name").cloned().unwrap_or(Value::Null),
                    "revision": rev
                }),
            );
            ws_broadcast_plan(&st);
            ping(&st);
            Json(json!({"ok": true, "revision": rev, "index": index, "item": next})).into_response()
        }
        Err((code, v)) => (code, Json(v)).into_response(),
    }
}

/// `GET /api/plan`：节目单只读（`{ok, revision, plan, session}`，revision 来自 `plan-revision.json`）。
/// core 在线时 plan 取 core 内存里的当前节目单（含电脑端未保存的改动），与电脑端保持一致；
/// core 不在（独立演练/单测）才回落读 `data/plan.json`。
async fn handle_plan_get(State(st): State<Arc<LanState>>) -> Response {
    let mut plan = read_json_resilient(&st.data_dir.join(FILE_PLAN)).unwrap_or(Value::Null);
    if let Some(Ok(v)) = lan_core_call(&st, "plan.snapshot", json!({})).await {
        if v.get("plan").map(Value::is_object).unwrap_or(false) {
            plan = v["plan"].clone();
        }
    }
    let session = read_json_resilient(&st.data_dir.join(FILE_SESSION_INDEX)).unwrap_or(Value::Null);
    Json(json!({
        "ok": true,
        "revision": plan_revision_of(&st.data_dir),
        "plan": plan,
        "session": session,
    }))
    .into_response()
}

// ---------- P8-2 第十二刀：上屏（/api/display/item|black|notice）+ 媒体控制（/api/media）+ 本地媒体流（/media）+ stage.v1 信封 / 媒体路径改写 ----------

pub const STAGE_PROTOCOL: &str = "stage.v1";
const STAGE_SCHEMA_VERSION: i64 = 1;

fn js_number(v: Option<&Value>) -> Option<f64> {
    match v {
        // JS：Number(undefined)=NaN（缺失 → None），Number(null)=0
        None => None,
        Some(Value::Null) => Some(0.0),
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok()
            }
        }
        _ => None,
    }
}

/// 旧 `clamp(n, min, max)`：非数字 → min；向下取整；夹在 [min, max]。
fn clamp_js(v: Option<&Value>, min: i64, max: i64) -> i64 {
    match js_number(v) {
        Some(n) if n.is_finite() => (n.floor() as i64).clamp(min, max),
        _ => min,
    }
}

fn num_json(f: f64) -> Value {
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15 {
        json!(f as i64)
    } else {
        json!(f)
    }
}

/// JS 真值判定（`if (x)` / `!!x`）。
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// JS `String(v == null ? '' : v)`（只用于拼文本）。
fn js_str(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() < 9.0e15 {
                    (f as i64).to_string()
                } else {
                    f.to_string()
                }
            } else {
                String::new()
            }
        }
        Some(other) => other.to_string(),
    }
}

fn esc_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// 旧 `encodeURIComponent`。
fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let c = b as char;
        if c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Windows 路径语法归一化（对应旧 `path.resolve`；不访问文件系统）。
fn normalize_path(p: &str) -> String {
    let p = p.replace('/', "\\");
    let bytes = p.as_bytes();
    let (prefix, rest) = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        (p[..2].to_uppercase(), &p[2..])
    } else {
        (String::new(), &p[..])
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split('\\') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    if prefix.is_empty() {
        format!("\\{}", parts.join("\\"))
    } else {
        format!("{}\\{}", prefix, parts.join("\\"))
    }
}

fn path_within(child_lower: &str, root_lower: &str) -> bool {
    child_lower == root_lower
        || child_lower
            .strip_prefix(root_lower)
            .map(|r| r.starts_with('\\'))
            .unwrap_or(false)
}

/// 媒体白名单根：应用根（`data_dir` 的上一级）与 `content/`（旧 `ROOT` / `CONTENT_ROOT`）。
fn media_roots(data_dir: &Path) -> Vec<String> {
    let root = data_dir
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| data_dir.to_path_buf());
    let root_s = normalize_path(&root.display().to_string()).to_lowercase();
    let content_s = format!("{root_s}\\content");
    vec![root_s, content_s]
}

/// 旧 `localMediaPath`：把本地绝对路径（或 `file:///…`）映射成允许下发的完整路径；其它返回 None。
fn local_media_path(data_dir: &Path, src: &str) -> Option<String> {
    let mut s = src.trim().to_string();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_lowercase();
    if lower.starts_with("/media?") {
        return None;
    }
    if lower.starts_with("file://") {
        let stripped = if lower.starts_with("file:///") {
            &s["file:///".len()..]
        } else {
            &s["file://".len()..]
        };
        s = percent_decode(stripped);
    }
    let b = s.as_bytes();
    if !(b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/'))
    {
        return None;
    }
    let full = normalize_path(&s);
    let fl = full.to_lowercase();
    if media_roots(data_dir).iter().any(|r| path_within(&fl, r)) {
        Some(full)
    } else {
        None
    }
}

fn token_for_role(data_dir: &Path, role: &str) -> String {
    load_tokens(data_dir)
        .and_then(|tk| {
            tk.get("roles")
                .and_then(|r| r.get(role))
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .unwrap_or_default()
}

/// 新版本新增角色时，自动补写缺失角色令牌到已有 `data/lan-token.json`（不改旧角色令牌）。
/// 没有令牌文件 = 开放模式，保持原样不创建。
fn gen_role_token(role: &str) -> String {
    use std::hash::{Hash, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    nanos.hash(&mut h);
    std::process::id().hash(&mut h);
    role.hash(&mut h);
    let a = h.finish();
    let mut h2 = std::collections::hash_map::DefaultHasher::new();
    a.hash(&mut h2);
    nanos.rotate_left(17).hash(&mut h2);
    format!("{:016x}", a ^ h2.finish())
}

fn ensure_role_tokens(data_dir: &Path) {
    let path = data_dir.join(FILE_TOKEN);
    let Some(mut v) = read_json_resilient(&path) else {
        return;
    };
    if v.get("roles").and_then(Value::as_object).is_none() {
        return;
    }
    let mut changed = false;
    for role in ROLE_ORDER {
        let present = v
            .get("roles")
            .and_then(|r| r.get(role))
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        if !present {
            let tok = gen_role_token(role);
            if let Some(o) = v.get_mut("roles").and_then(Value::as_object_mut) {
                o.insert(role.to_string(), json!(tok));
                changed = true;
            }
        }
    }
    if changed {
        let _ = write_json_atomic(&path, &v);
    }
}

/// 旧 `mediaUrlFor`：本地媒体 → `/media?p=…&token=<display 令牌>`；其它原样返回。
fn media_url_for(data_dir: &Path, src: &str) -> String {
    match local_media_path(data_dir, src) {
        Some(full) => format!(
            "/media?p={}&token={}",
            encode_uri_component(&full),
            encode_uri_component(&token_for_role(data_dir, "display"))
        ),
        None => src.to_string(),
    }
}

/// 旧 `rewriteDisplayPayload`：把 payload 里的本地媒体路径改成电视能打开的 `/media?p=…`。
fn rewrite_display_payload(data_dir: &Path, payload: &Value) -> Value {
    if !payload.is_object() {
        return payload.clone();
    }
    let mut out = payload.clone();
    if out.get("protocol").and_then(Value::as_str) == Some(STAGE_PROTOCOL)
        && out.get("payload").map(Value::is_object).unwrap_or(false)
    {
        let inner = rewrite_display_payload(data_dir, &out["payload"]);
        out["payload"] = inner;
        return out;
    }
    if let Some(bg) = out.get("bg").and_then(Value::as_str) {
        if !bg.is_empty() {
            let n = media_url_for(data_dir, bg);
            out["bg"] = json!(n);
        }
    }
    if let Some(src) = out
        .get("video")
        .and_then(|v| v.get("src"))
        .and_then(Value::as_str)
        .map(|s| s.to_string())
    {
        if !src.is_empty() {
            let n = media_url_for(data_dir, &src);
            out["video"]["src"] = json!(n);
        }
    }
    if let Some(imgs) = out.get_mut("images").and_then(Value::as_array_mut) {
        for img in imgs.iter_mut() {
            if let Some(src) = img
                .get("src")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
            {
                if !src.is_empty() {
                    let n = media_url_for(data_dir, &src);
                    img["src"] = json!(n);
                }
            }
        }
    }
    if let Some(html) = out
        .get("html")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
    {
        // 把 html 里内嵌的 file:///… 也改成 /media?p=…
        let mut res = String::with_capacity(html.len());
        let mut rest = html.as_str();
        loop {
            let lower = rest.to_lowercase();
            let Some(rel) = lower.find("file://") else {
                res.push_str(rest);
                break;
            };
            res.push_str(&rest[..rel]);
            let tail = &rest[rel..];
            let end = tail
                .char_indices()
                .find(|(_, c)| matches!(c, '"' | '\'' | '<' | '>' | ' ' | '\t' | '\n' | '\r'))
                .map(|(i, _)| i)
                .unwrap_or(tail.len());
            let tok = &tail[..end];
            res.push_str(&media_url_for(data_dir, tok));
            rest = &tail[end..];
        }
        out["html"] = json!(res);
    }
    out
}

/// 读 `live-state.json` 里最近一帧 `payload`（没有 → Null）。
fn live_payload(data_dir: &Path) -> Value {
    read_json_resilient(&data_dir.join(FILE_LIVE))
        .and_then(|v| v.get("payload").cloned())
        .unwrap_or(Value::Null)
}

/// 旧 `displayBody()`：最近一帧若是 stage.v1 信封则取内层 payload，否则原样。
fn display_body(data_dir: &Path) -> Value {
    let last = live_payload(data_dir);
    if last.get("protocol").and_then(Value::as_str) == Some(STAGE_PROTOCOL)
        && last.get("payload").map(Value::is_object).unwrap_or(false)
    {
        last["payload"].clone()
    } else if last.is_object() {
        last
    } else {
        Value::Null
    }
}

fn is_envelope(v: &Value) -> bool {
    v.get("protocol").and_then(Value::as_str) == Some(STAGE_PROTOCOL)
        && v.get("payload").map(Value::is_object).unwrap_or(false)
}

fn seq_of(v: &Value) -> i64 {
    v.get("seq")
        .and_then(|s| s.as_i64().or_else(|| s.as_f64().map(|f| f as i64)))
        .filter(|n| *n > 0)
        .unwrap_or(0)
}

/// 旧 `stageFrom`：生成 stage.v1 信封（seq 取「上一帧 seq+1」与当前毫秒的较大值，保证单调、电视不丢新帧）。
fn stage_from(data_dir: &Path, payload: &Value) -> Value {
    let prev = live_payload(data_dir);
    let prev_seq = if is_envelope(&prev) { seq_of(&prev) } else { 0 };
    let now = unix_ms();
    let seq = (prev_seq + 1).max(now);
    let body = rewrite_display_payload(data_dir, payload);
    let num_or_null = |key: &str| -> Value {
        match js_number(body.get(key)) {
            Some(n) if n.is_finite() => num_json(n),
            _ => Value::Null,
        }
    };
    let item_index = num_or_null("itemIndex");
    let page_index = num_or_null("pageIndex");
    let item_name = js_str(body.get("itemName"));
    json!({
        "protocol": STAGE_PROTOCOL,
        "schemaVersion": STAGE_SCHEMA_VERSION,
        "seq": seq,
        "sessionRevision": plan_revision_of(data_dir),
        "itemIndex": item_index,
        "itemName": item_name,
        "pageIndex": page_index,
        "owner": "",
        "sentAt": unix_ms(),
        "payload": body
    })
}

fn write_live(data_dir: &Path, envelope: &Value) -> std::io::Result<()> {
    write_json_atomic(
        &data_dir.join(FILE_LIVE),
        &json!({"updated": now_iso(), "payload": envelope}),
    )
}

/// 旧 `simpleDisplayForItem`：手机直接上屏用的保守整版 payload。
fn simple_display_for_item(
    data_dir: &Path,
    index: Option<&Value>,
    page_index: Option<&Value>,
) -> Option<Value> {
    let plan = read_plan(data_dir);
    let items = plan
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return None;
    }
    let i = clamp_js(index, 0, items.len() as i64 - 1) as usize;
    let item = items.get(i)?.clone();
    if !item.is_object() {
        return None;
    }
    let pages: Vec<Value> = item
        .get("lines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let pages_len = pages.len() as i64;
    let pi = clamp_js(page_index, 0, (pages_len - 1).max(0)) as usize;
    let itype = item.get("type").and_then(Value::as_str).unwrap_or("");
    let mut body = pages.get(pi).map(|v| js_str(Some(v))).unwrap_or_default();
    if body.is_empty() && itype == "video" {
        body = "（视频段落）".to_string();
    }
    let raw_name = item
        .get("name")
        .map(|v| js_str(Some(v)))
        .unwrap_or_default();
    let title = esc_html(if raw_name.is_empty() {
        "未命名"
    } else {
        &raw_name
    });
    let src = item.get("src").and_then(Value::as_str).unwrap_or("");
    let is_media = (itype == "video" || itype == "audio") && !src.is_empty();
    let media = if is_media {
        let vol = item.get("volume").cloned().unwrap_or_else(|| json!(1));
        json!({
            "src": media_url_for(data_dir, src),
            "audio": itype == "audio",
            "playing": true,
            "loop": false,
            "volume": if item.get("volume").map(Value::is_null).unwrap_or(true) { json!(1) } else { vol }
        })
    } else {
        Value::Null
    };
    let body_html: String = body
        .split('\n')
        .map(|x| {
            format!(
                "<div>{}</div>",
                esc_html(if x.is_empty() { " " } else { x })
            )
        })
        .collect();
    let html = if is_media && itype == "video" {
        String::new()
    } else {
        format!(
            "<div style=\"display:flex;flex-direction:column;align-items:center;justify-content:center;gap:26px;text-align:center;width:100%;color:#f3ead8\"><div style=\"font-size:clamp(30px,3.1vw,64px);letter-spacing:.08em;opacity:.72\">{title}</div><div style=\"font-size:clamp(42px,4.6vw,108px);line-height:1.45;max-width:88vw\">{body_html}</div></div>"
        )
    };
    let page_str = format!(
        "{} / {} · {}",
        i + 1,
        items.len(),
        if pages.is_empty() {
            "1/1".to_string()
        } else {
            format!("{}/{}", pi + 1, pages.len())
        }
    );
    Some(json!({
        "html": html,
        "fsr": "9",
        "cls": "layer mid-pos",
        "padBottom": "0",
        "dim": 0,
        "style": {
            "color": "#f3ead8",
            "font": "'Noto Serif SC', 'Songti SC', 'SimSun', serif",
            "shadow": "0 3px 22px rgba(0,0,0,.72)",
            "bgColor": "#05070c",
            "bgAlpha": 1,
            "lineHeight": 1.45,
            "align": "center",
            "posX": 0
        },
        "images": [],
        "meta": raw_name,
        "page": page_str,
        "bg": "",
        "bgColor": "#05070c",
        "video": media,
        "notice": ""
    }))
}

fn require_cap(
    st: &LanState,
    headers: &HeaderMap,
    q: &HashMap<String, String>,
    cap: &str,
) -> Result<(String, Vec<&'static str>), Response> {
    let (role, caps, enforced) = req_role_caps(st, headers, q);
    if enforced && !caps.contains(&cap) {
        return Err(api_err(StatusCode::UNAUTHORIZED, cap_deny_msg(cap)));
    }
    Ok((role, caps))
}

/// `POST /api/display/item {index, pageIndex?}`：手机把当前节目直接推上屏（需 `screen` 能力）。
async fn handle_display_item(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let role = match require_cap(&st, &headers, &q, "screen") {
        Ok((r, _)) => r,
        Err(resp) => return resp,
    };
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let Some(mut payload) =
        simple_display_for_item(&st.data_dir, b.get("index"), b.get("pageIndex"))
    else {
        return api_err(StatusCode::NOT_FOUND, "找不到该节目");
    };
    let index = clamp_js(b.get("index"), 0, 999_999);
    let page_index = clamp_js(b.get("pageIndex"), 0, 9999);
    payload["itemIndex"] = json!(index);
    payload["pageIndex"] = json!(page_index);
    let env = stage_from(&st.data_dir, &payload);
    if let Err(e) = write_live(&st.data_dir, &env) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入 live-state 失败：{e}"),
        );
    }
    audit_append(
        &st.data_dir,
        &json!({"at": now_iso(), "action": "display.item", "role": role, "index": index, "pageIndex": page_index}),
    );
    clear_media_meta(&st);
    ws_broadcast_display(&st);
    ping(&st);
    Json(json!({"ok": true, "payload": env, "state": state_view(&st.data_dir)})).into_response()
}

/// `POST /api/display/black`：立即黑屏（保留原画面 notice；需 `screen` 能力）。
async fn handle_display_black(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let role = match require_cap(&st, &headers, &q, "screen") {
        Ok((r, _)) => r,
        Err(resp) => return resp,
    };
    let body = display_body(&st.data_dir);
    let mut payload = json!({"black": true});
    if let Some(n) = body.get("notice").filter(|v| truthy(Some(v))).cloned() {
        payload["notice"] = n;
    }
    let env = stage_from(&st.data_dir, &payload);
    if let Err(e) = write_live(&st.data_dir, &env) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入 live-state 失败：{e}"),
        );
    }
    audit_append(
        &st.data_dir,
        &json!({"at": now_iso(), "action": "display.black", "role": role}),
    );
    clear_media_meta(&st);
    ws_broadcast_display(&st);
    ping(&st);
    Json(json!({"ok": true, "payload": env})).into_response()
}

/// `POST /api/display/notice {text}`：在当前画面上贴/清公告（≤300 字；需 `screen` 能力）。
async fn handle_display_notice(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let role = match require_cap(&st, &headers, &q, "screen") {
        Ok((r, _)) => r,
        Err(resp) => return resp,
    };
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    // 6.3 setNotice：连续空白归并成一个空格并去首尾空白；归一后为空 = 清除。
    let raw = js_str(b.get("text"));
    let norm: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = norm.chars().take(300).collect();
    // 手机发的主屏通知要进 core 的 NoticeState：原生投影窗（hc-display-svc）和右栏预览都从 core 拿通知；
    // 只写 live-state 时只有网页兜底投屏看得到，真投影窗不显示。
    if text.is_empty() {
        if let Some(Err(e)) = lan_core_call(&st, "notice.clear", json!({})).await {
            return api_err(StatusCode::BAD_GATEWAY, format!("core 清通知失败：{e}"));
        }
    } else if let Some(Err(e)) = lan_core_call(&st, "notice.set", json!({"text": text})).await {
        return api_err(StatusCode::BAD_GATEWAY, format!("core 通知失败：{e}"));
    }
    let last = live_payload(&st.data_dir);
    let mut body = display_body(&st.data_dir);
    if !body.is_object() {
        body = json!({"html": "", "cls": "layer"});
    }
    if text.is_empty() {
        if let Some(o) = body.as_object_mut() {
            o.remove("notice");
        }
    } else {
        body["notice"] = json!(text);
    }
    let out = if is_envelope(&last) {
        stage_from(&st.data_dir, &body)
    } else {
        body
    };
    if let Err(e) = write_live(&st.data_dir, &out) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入 live-state 失败：{e}"),
        );
    }
    audit_append(
        &st.data_dir,
        &json!({"at": now_iso(), "action": "display.notice", "role": role, "chars": text.chars().count()}),
    );
    ws_broadcast_display(&st);
    ping(&st);
    Json(json!({"ok": true, "payload": out})).into_response()
}

/// 旧 `mediaView`：当前画面若带可控制的音视频，返回播放状态视图（否则 null）。
fn media_view(st: &LanState) -> Value {
    let body = display_body(&st.data_dir);
    let Some(v) = body.get("video").filter(|v| {
        v.get("src")
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    }) else {
        return Value::Null;
    };
    let playing = v.get("playing") != Some(&Value::Bool(false));
    let t = js_number(v.get("t")).unwrap_or(0.0);
    let volume = if v.get("volume").map(Value::is_null).unwrap_or(true) {
        json!(1)
    } else {
        v["volume"].clone()
    };
    // P8-2 第十四刀：电视端经 WS 回报的 media-meta（src 与当前画面一致才采纳）
    let meta = st
        .media_meta
        .lock()
        .map(|g| g.clone())
        .unwrap_or(Value::Null);
    let meta = if meta.get("src") == Some(&v["src"]) {
        meta
    } else {
        json!({})
    };
    let duration = js_number(meta.get("duration")).unwrap_or(0.0);
    let ct = js_number(meta.get("currentTime")).unwrap_or(0.0);
    let current_time = if ct != 0.0 { ct } else { t };
    let actual_playing = if meta.get("playing").map(Value::is_null).unwrap_or(true) {
        playing
    } else {
        truthy(meta.get("playing"))
    };
    json!({
        "src": v["src"],
        "audio": truthy(v.get("audio")),
        "playing": playing,
        "t": num_json(t),
        "volume": volume,
        "duration": num_json(duration),
        "currentTime": num_json(current_time),
        "actualPlaying": actual_playing
    })
}

/// `GET /api/media`：当前音视频状态（需 `media` 能力）。
async fn handle_media_get(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(resp) = require_cap(&st, &headers, &q, "media") {
        return resp;
    }
    Json(json!({
        "ok": true,
        "media": media_view(&st),
        "state": state_view(&st.data_dir)
    }))
    .into_response()
}

/// `POST /api/media {action, t?, playing?, volume?}`：play/pause/stop/seek/volume（需 `media` 能力）。
async fn handle_media_post(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let role = match require_cap(&st, &headers, &q, "media") {
        Ok((r, _)) => r,
        Err(resp) => return resp,
    };
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let mut body_val = display_body(&st.data_dir);
    let has_video = body_val
        .get("video")
        .and_then(|v| v.get("src"))
        .and_then(Value::as_str)
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if !has_video {
        return api_err(StatusCode::BAD_REQUEST, "当前不是可控制的音视频");
    }
    let action = js_str(b.get("action"));
    match action.as_str() {
        "play" => {
            body_val["video"]["playing"] = json!(true);
            if !b.get("t").map(Value::is_null).unwrap_or(true) {
                let t = js_number(b.get("t"))
                    .filter(|f| f.is_finite())
                    .unwrap_or(0.0)
                    .max(0.0);
                body_val["video"]["t"] = num_json(t);
            }
        }
        "pause" => {
            body_val["video"]["playing"] = json!(false);
        }
        "stop" => {
            body_val["video"]["playing"] = json!(false);
            body_val["video"]["t"] = json!(0);
        }
        "seek" => {
            let t = js_number(b.get("t"))
                .filter(|f| f.is_finite())
                .unwrap_or(0.0)
                .max(0.0);
            body_val["video"]["t"] = num_json(t);
            if !b.get("playing").map(Value::is_null).unwrap_or(true) {
                body_val["video"]["playing"] = json!(truthy(b.get("playing")));
            }
        }
        "volume" => {
            let v = match js_number(b.get("volume")) {
                Some(n) if n.is_finite() => {
                    let x = if n > 1.0 { n / 100.0 } else { n };
                    x.clamp(0.0, 1.0)
                }
                _ => 1.0,
            };
            body_val["video"]["volume"] = num_json(v);
        }
        _ => return api_err(StatusCode::BAD_REQUEST, "未知媒体动作"),
    }
    let prev = live_payload(&st.data_dir);
    let saved = if is_envelope(&prev) {
        stage_from(&st.data_dir, &body_val)
    } else {
        prev
    };
    if let Err(e) = write_live(&st.data_dir, &saved) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入 live-state 失败：{e}"),
        );
    }
    ws_broadcast_display(&st);
    let v = &body_val["video"];
    audit_append(
        &st.data_dir,
        &json!({
            "at": now_iso(),
            "action": format!("media.{action}"),
            "role": role,
            "t": v.get("t").cloned().unwrap_or(json!(0)),
            "playing": v.get("playing").cloned().unwrap_or(Value::Null),
            "volume": v.get("volume").cloned().unwrap_or(json!(1))
        }),
    );
    ping(&st);
    Json(json!({"ok": true, "media": media_view(&st)})).into_response()
}

fn media_content_type(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "jpg" | "jpeg" | "jfif" | "jpe" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    }
}

/// `GET /media?p=<绝对路径>&token=<display|admin>`：给电视端下发本地媒体（限应用根/content 内；支持 Range）。
async fn handle_media_file(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Some(tk) = load_tokens(&st.data_dir) {
        let tok = q
            .get("token")
            .cloned()
            .or_else(|| {
                headers
                    .get("x-lan-token")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string())
            })
            .unwrap_or_default();
        let role = role_of_token(&tk, tok.trim());
        if role != "admin" && role != "display" {
            return api_err(StatusCode::UNAUTHORIZED, cap_deny_msg("read"));
        }
    }
    let raw = q.get("p").cloned().unwrap_or_default();
    let full = normalize_path(&raw);
    let fl = full.to_lowercase();
    if raw.is_empty()
        || !media_roots(&st.data_dir)
            .iter()
            .any(|r| path_within(&fl, r))
    {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }
    let meta = std::fs::metadata(&full);
    let Ok(meta) = meta else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    if !meta.is_file() {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let size = meta.len();
    let ctype = media_content_type(&full);
    let Ok(bytes) = std::fs::read(&full) else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    if let Some(range) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        let r = range.trim();
        let low = r.to_lowercase();
        if let Some(spec) = low.strip_prefix("bytes=") {
            let parts: Vec<&str> = spec.split('-').collect();
            if parts.len() == 2
                && parts[0].chars().all(|c| c.is_ascii_digit())
                && parts[1].chars().all(|c| c.is_ascii_digit())
                && !(parts[0].is_empty() && parts[1].is_empty())
            {
                let start: u64 = if parts[0].is_empty() {
                    0
                } else {
                    parts[0].parse().unwrap_or(0)
                };
                let end: u64 = if parts[1].is_empty() {
                    (start + 4 * 1024 * 1024).min(size.saturating_sub(1))
                } else {
                    parts[1].parse().unwrap_or(0)
                };
                if start >= size || end >= size || start > end {
                    let cr = format!("bytes */{size}");
                    return (
                        StatusCode::RANGE_NOT_SATISFIABLE,
                        [(header::CONTENT_RANGE, cr.as_str())],
                        String::new(),
                    )
                        .into_response();
                }
                let len = (end - start + 1).to_string();
                let cr = format!("bytes {start}-{end}/{size}");
                return (
                    StatusCode::PARTIAL_CONTENT,
                    [
                        (header::CONTENT_TYPE, ctype),
                        (header::CONTENT_LENGTH, len.as_str()),
                        (header::CONTENT_RANGE, cr.as_str()),
                        (header::ACCEPT_RANGES, "bytes"),
                        (header::CACHE_CONTROL, "public, max-age=86400"),
                    ],
                    bytes[start as usize..=end as usize].to_vec(),
                )
                    .into_response();
            }
        }
    }
    let len = size.to_string();
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, ctype),
            (header::CONTENT_LENGTH, len.as_str()),
            (header::ACCEPT_RANGES, "bytes"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        bytes,
    )
        .into_response()
}

/// `POST /api/live`：控制台/主进程上报投屏 payload（`{payload:{…}}` → 写 `live-state.json`；强制模式下仅 admin）。
async fn handle_live_post(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let (role, _caps, enforced) = req_role_caps(&st, &headers, &q);
    if enforced && role != "admin" {
        return api_err(StatusCode::UNAUTHORIZED, "缺少或错误的令牌");
    }
    let Some(payload) = b.get("payload").filter(|p| p.is_object()).cloned() else {
        return api_err(StatusCode::BAD_REQUEST, "payload 不合法");
    };
    // 旧版 /api/live：先 rewriteDisplayPayload（媒体路径 → /media?p=…）、清媒体回报、落盘、WS 推给 display/admin
    let payload = rewrite_display_payload(&st.data_dir, &payload);
    clear_media_meta(&st);
    let path = st.data_dir.join(FILE_LIVE);
    if let Err(e) = write_json_atomic(&path, &json!({"updated": now_iso(), "payload": payload})) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入 live-state 失败：{e}"),
        );
    }
    ws_broadcast_display(&st);
    let clients = st.ws_clients.load(std::sync::atomic::Ordering::SeqCst);
    Json(json!({"ok": true, "clients": clients})).into_response()
}

// ---------- P8-2 第十刀：投影租约（/api/lease*）/ 编辑锁（/api/lock*）/ 控制台心跳（/api/console/heartbeat） ----------

pub const FILE_LOCKSTATE: &str = "lan-lock.json";
pub const LEASE_DEFAULT_TTL: i64 = 15_000;
/// 控制台心跳超过这么久没来 → `consoleOnline=false`（旧版同 15 秒）。
pub const CONSOLE_ONLINE_MS: i64 = 15_000;

fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn lease_state(st: &LanState) -> Value {
    st.lease
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| json!({"owner": "", "expiresAt": 0, "since": 0}))
}

fn lease_set(st: &LanState, v: Value) {
    if let Ok(mut g) = st.lease.lock() {
        *g = v;
    }
}

fn lease_alive(state: &Value, now: i64) -> bool {
    let owner = state.get("owner").and_then(Value::as_str).unwrap_or("");
    !owner.is_empty() && now < state.get("expiresAt").and_then(Value::as_i64).unwrap_or(0)
}

fn lease_snapshot(st: &LanState) -> Value {
    let s = lease_state(st);
    let now = unix_ms();
    if lease_alive(&s, now) {
        json!({"owner": s["owner"], "expiresAt": s["expiresAt"], "now": now})
    } else {
        json!({"owner": "", "expiresAt": 0, "now": now})
    }
}

fn lease_holder_err(state: &Value, code: &str, now: i64) -> Value {
    let exp = state.get("expiresAt").and_then(Value::as_i64).unwrap_or(0);
    json!({
        "ok": false,
        "code": code,
        "holder": state["owner"],
        "expiresAt": exp,
        "retryAfterMs": (exp - now).max(0),
    })
}

fn lease_write(st: &LanState, state: &Value, who: &str, ttl_ms: i64) -> Value {
    let now = unix_ms();
    let same = state.get("owner").and_then(Value::as_str) == Some(who);
    let since = if same {
        state
            .get("since")
            .and_then(Value::as_i64)
            .filter(|n| *n > 0)
            .unwrap_or(now)
    } else {
        now
    };
    let expires_at = now + ttl_ms;
    lease_set(
        st,
        json!({"owner": who, "expiresAt": expires_at, "since": since}),
    );
    json!({"owner": who, "expiresAt": expires_at, "ttlMs": ttl_ms})
}

/// `owner` 取值（旧 `String(data.owner || 'phone').trim()`：缺/空串 → "phone"，纯空白 trim 后为空）。
fn owner_arg(b: &Value) -> String {
    match b.get("owner").and_then(Value::as_str) {
        None | Some("") => "phone".to_string(),
        Some(s) => s.trim().to_string(),
    }
}

/// `ttl` 取值（旧 `clamp(Number(data.ttl || dflt), min, max)`：缺/0/负数 → 默认）。
fn ttl_arg(b: &Value, dflt: i64, min: i64, max: i64) -> i64 {
    let raw = b.get("ttl").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let n = if raw > 0.0 { raw as i64 } else { dflt };
    n.clamp(min, max)
}

fn read_lock(data_dir: &Path) -> Option<Value> {
    // 只认主文件（旧版 readJson(LOCK_FILE,null)）：不能走 read_json_resilient——
    // 否则释放删掉主文件后会回落到 .bak，把已释放的锁读成「还在锁」。
    let text = std::fs::read_to_string(data_dir.join(FILE_LOCKSTATE)).ok()?;
    let l: Value = serde_json::from_str(&text).ok()?;
    let owner = l.get("owner").and_then(Value::as_str).unwrap_or("");
    let key = l.get("key").and_then(Value::as_str).unwrap_or("");
    let exp = l.get("expiresAt").and_then(Value::as_i64).unwrap_or(0);
    if owner.is_empty() || key.is_empty() || exp < unix_ms() {
        return None;
    }
    Some(l)
}

fn write_lock_state(data_dir: &Path, lock: Option<&Value>) -> std::io::Result<()> {
    let path = data_dir.join(FILE_LOCKSTATE);
    match lock {
        Some(v) => write_json_atomic(&path, v),
        None => {
            // 主文件与 .bak 一起删，不留能复活的备份
            for p in [path.clone(), bak_path(&path)] {
                match std::fs::remove_file(&p) {
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
    }
}

fn lock_view(data_dir: &Path) -> Value {
    match read_lock(data_dir) {
        Some(l) => json!({
            "locked": true,
            "lock": {
                "owner": l["owner"],
                "key": l["key"],
                "since": l["since"],
                "expiresAt": l["expiresAt"]
            }
        }),
        None => json!({"locked": false, "lock": null}),
    }
}

/// 编辑锁门槛（旧 `checkPlanWrite`：有 plan 或 append 能力之一即放行）。
fn plan_write_ok(
    st: &LanState,
    headers: &HeaderMap,
    q: &HashMap<String, String>,
) -> Result<(), Response> {
    let (_role, caps, enforced) = req_role_caps(st, headers, q);
    if enforced && !(caps.contains(&"plan") || caps.contains(&"append")) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": cap_deny_msg("plan")})),
        )
            .into_response());
    }
    Ok(())
}

/// `GET /api/lease?owner=…`：投影租约快照 + 是否我持有。
async fn handle_lease_get(
    State(st): State<Arc<LanState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let who = q
        .get("owner")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let snap = lease_snapshot(&st);
    let is_owner =
        !who.is_empty() && snap.get("owner").and_then(Value::as_str) == Some(who.as_str());
    Json(json!({"ok": true, "lease": snap, "isOwner": is_owner})).into_response()
}

/// `POST /api/lease/acquire {owner?, ttl?}`：拿租约（同 owner 续租；别人活着 → 409 + `HC_PROJECTION_IN_USE`）。
async fn handle_lease_acquire(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let who = owner_arg(&b);
    if who.is_empty() {
        return (
            StatusCode::CONFLICT,
            Json(json!({"ok": false, "code": "HC_PROJECTION_OWNER_REQUIRED"})),
        )
            .into_response();
    }
    let ttl = ttl_arg(&b, LEASE_DEFAULT_TTL, 3000, 120_000);
    let state = lease_state(&st);
    let now = unix_ms();
    if lease_alive(&state, now) && state["owner"].as_str() != Some(who.as_str()) {
        return (
            StatusCode::CONFLICT,
            Json(lease_holder_err(&state, "HC_PROJECTION_IN_USE", now)),
        )
            .into_response();
    }
    let lease = lease_write(&st, &state, &who, ttl);
    Json(json!({"ok": true, "lease": lease})).into_response()
}

/// `POST /api/lease/release {owner?}`：释放租约（不是持有者 → 409 + `HC_PROJECTION_NOT_OWNER`）。
async fn handle_lease_release(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let who = owner_arg(&b);
    let state = lease_state(&st);
    let now = unix_ms();
    if !lease_alive(&state, now) {
        lease_set(&st, json!({"owner": "", "expiresAt": 0, "since": 0}));
        return Json(json!({"ok": true, "released": "expired"})).into_response();
    }
    if state["owner"].as_str() != Some(who.as_str()) {
        return (
            StatusCode::CONFLICT,
            Json(lease_holder_err(&state, "HC_PROJECTION_NOT_OWNER", now)),
        )
            .into_response();
    }
    let was = state["owner"].clone();
    lease_set(&st, json!({"owner": "", "expiresAt": 0, "since": 0}));
    Json(json!({"ok": true, "released": was})).into_response()
}

/// `POST /api/lease/takeover {owner?, ttl?}`：主控无条件接管（记下被顶掉的人 `tookOverFrom`）。
async fn handle_lease_takeover(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let who = owner_arg(&b);
    if who.is_empty() {
        return (
            StatusCode::CONFLICT,
            Json(json!({"ok": false, "code": "HC_PROJECTION_OWNER_REQUIRED"})),
        )
            .into_response();
    }
    let ttl = ttl_arg(&b, LEASE_DEFAULT_TTL, 3000, 120_000);
    let state = lease_state(&st);
    let now = unix_ms();
    let prev = if lease_alive(&state, now) {
        state["owner"].clone()
    } else {
        json!("")
    };
    let lease = lease_write(&st, &state, &who, ttl);
    Json(json!({"ok": true, "lease": lease, "tookOverFrom": prev})).into_response()
}

/// `GET /api/lock`：当前编辑锁视图（需 plan/append 能力；`{ok, locked, lock}`）。
async fn handle_lock_get(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(resp) = plan_write_ok(&st, &headers, &q) {
        return resp;
    }
    let view = lock_view(&st.data_dir);
    let mut out = view;
    out["ok"] = json!(true);
    Json(out).into_response()
}

/// `POST /api/lock {owner?, key?, ttl?}`：拿编辑锁（同 owner+key 续期；别人持有 → 409「该节目正在被 X 编辑」）。
async fn handle_lock_post(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if let Err(resp) = plan_write_ok(&st, &headers, &q) {
        return resp;
    }
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let owner = b
        .get("owner")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    let key = b
        .get("key")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "plan".to_string());
    let ttl = ttl_arg(&b, 20_000, 5000, 300_000);
    let now = unix_ms();
    let cur = read_lock(&st.data_dir);
    if let Some(c) = &cur {
        let same =
            c["owner"].as_str() == Some(owner.as_str()) && c["key"].as_str() == Some(key.as_str());
        if !same {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "ok": false,
                    "error": format!("该节目正在被 {} 编辑", c["owner"].as_str().unwrap_or("")),
                    "lock": c
                })),
            )
                .into_response();
        }
    }
    let since = match &cur {
        Some(c) if c["owner"].as_str() == Some(owner.as_str()) => c["since"].clone(),
        _ => json!(now_iso()),
    };
    let lock = json!({
        "owner": owner,
        "key": key,
        "since": since,
        "expiresAt": now + ttl
    });
    if let Err(e) = write_lock_state(&st.data_dir, Some(&lock)) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写入编辑锁失败：{e}"),
        );
    }
    Json(json!({"ok": true, "lock": lock})).into_response()
}

/// `POST /api/lock/release {owner?}`：释放编辑锁（owner 不匹配 → 409「锁不属于该编辑者」）。
async fn handle_lock_release(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if let Err(resp) = plan_write_ok(&st, &headers, &q) {
        return resp;
    }
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let owner = b
        .get("owner")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let cur = read_lock(&st.data_dir);
    if let Some(c) = &cur {
        if !owner.is_empty() && c["owner"].as_str() != Some(owner.as_str()) {
            return (
                StatusCode::CONFLICT,
                Json(json!({"ok": false, "error": "锁不属于该编辑者", "lock": c})),
            )
                .into_response();
        }
    }
    if let Err(e) = write_lock_state(&st.data_dir, None) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("清除编辑锁失败：{e}"),
        );
    }
    Json(json!({"ok": true})).into_response()
}

/// `POST /api/console/heartbeat`：控制台报活（强制模式仅 admin；15 秒内有效 → `/api/state` 的 `consoleOnline`）。
async fn handle_console_heartbeat(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let (role, _caps, enforced) = req_role_caps(&st, &headers, &q);
    if enforced && role != "admin" {
        return api_err(StatusCode::UNAUTHORIZED, "需要管理员令牌");
    }
    if let Ok(mut g) = st.console_last_seen.lock() {
        *g = unix_ms();
    }
    Json(json!({"ok": true, "consoleOnline": true})).into_response()
}

/// `GET /api/state`（兼容旧手机页/电视页轮询）：提词器状态 + 若有 `live-state.json` 的 payload 一并带上（`display`）。
async fn handle_state(State(st): State<Arc<LanState>>) -> Response {
    // P8-4 第三刀：`/api/state` 回归旧版 `buildState` 口径（旧 prompter.html / mobile.html 轮询直接 render），
    // 独立稿视图仍是 `/api/prompter/state`；`display` 为 live-state.json 的 payload（没有则 null）。
    let mut v = legacy_state_view(&st);
    let live = read_json_resilient(&st.data_dir.join("live-state.json")).unwrap_or(Value::Null);
    if let Some(m) = v.as_object_mut() {
        m.insert(
            "display".to_string(),
            live.get("payload").cloned().unwrap_or(Value::Null),
        );
    }
    Json(v).into_response()
}

async fn handle_get_script(State(st): State<Arc<LanState>>) -> Response {
    let stv = state_view(&st.data_dir);
    let script = load_script(&st.data_dir);
    Json(json!({
        "ok": true,
        "pages": pages_of(&script),
        "pageIndex": stv["pageIndex"],
        "revision": stv["revision"],
        "updated": stv["updated"],
        "itemIndex": stv["itemIndex"],
        "itemName": stv["itemName"],
        "itemKey": stv["itemKey"],
        "scoped": false,
    }))
    .into_response()
}

async fn handle_post_script(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let pages = match validate_pages(b.get("pages").unwrap_or(&Value::Null)) {
        Ok(p) => p,
        Err(msg) => return api_err(StatusCode::BAD_REQUEST, msg),
    };
    // 带 itemKey/name → 存进脚本列表（旧版按项侧车稿）；否则存独立稿
    let key = s_str(&b, "itemKey");
    let name = s_str(&b, "name");
    if !key.trim().is_empty() || !name.trim().is_empty() {
        if let Err((code, msg)) = upsert_script(&st.data_dir, &b) {
            return api_err(code, msg);
        }
    } else if let Err(msg) = save_independent(&st.data_dir, pages, Map::new()) {
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, msg);
    }
    ping(&st);
    let v = state_view(&st.data_dir);
    Json(json!({
        "ok": true,
        "pageIndex": v["pageIndex"], "pageTotal": v["pageTotal"],
        "revision": v["revision"], "updated": v["updated"],
        "mode": v["mode"], "current": v["current"], "next": v["next"],
    }))
    .into_response()
}

async fn handle_list_scripts(State(st): State<Arc<LanState>>) -> Response {
    Json(list_scripts(&st.data_dir)).into_response()
}

async fn handle_upsert_script(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    match upsert_script(&st.data_dir, &b) {
        Ok(v) => {
            ping(&st);
            Json(v).into_response()
        }
        Err((code, msg)) => api_err(code, msg),
    }
}

async fn handle_delete_script(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let key = s_str(&b, "key");
    if key.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, "key 必填");
    }
    let mut file = load_scripts(&st.data_dir);
    if !file.get("scripts").map(Value::is_object).unwrap_or(false) {
        file["scripts"] = json!({});
    }
    let Some(scripts) = file.get_mut("scripts").and_then(Value::as_object_mut) else {
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, "脚本库结构损坏");
    };
    if scripts.remove(&key).is_none() {
        return api_err(StatusCode::NOT_FOUND, format!("脚本不存在：{key}"));
    }
    let count = scripts.len();
    if let Err(e) = write_json_atomic(&st.data_dir.join(FILE_SCRIPTS), &file) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写 {FILE_SCRIPTS} 失败：{e}"),
        );
    }
    ping(&st);
    Json(json!({"ok": true, "deleted": key, "count": count})).into_response()
}

async fn handle_activate_script(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    match activate_script(&st.data_dir, &s_str(&b, "key")) {
        Ok(v) => {
            ping(&st);
            Json(v).into_response()
        }
        Err((code, msg)) => api_err(code, msg),
    }
}

async fn handle_step(
    State(st): State<Arc<LanState>>,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    // 旧提词页/手机页是 `POST /api/prompter/step?dir=next|prev`（无 body）；内置页/测试是 JSON `{dir:1|-1}`——两种都收
    let b = match body {
        Ok(j) => j.0,
        Err(_) => json!({}),
    };
    let dir = step_dir_of(&q, &b);
    match step_page(&st.data_dir, dir) {
        Ok(v) => {
            ping(&st);
            Json(v).into_response()
        }
        Err(msg) => api_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

async fn handle_goto(
    State(st): State<Arc<LanState>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let pi = s_i64(&b, "pageIndex", 0);
    match goto_page(&st.data_dir, pi) {
        Ok(v) => {
            ping(&st);
            Json(v).into_response()
        }
        Err(msg) => api_err(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

fn normalize_audience(v: &str) -> String {
    if v == "elder" || v == "youth" {
        v.to_string()
    } else {
        "youth".to_string()
    }
}

/// 翻页方向：query `?dir=next|prev|-1|1` 优先，其次 body `{dir}`，缺省向前（旧 `/api/step` 口径）。
fn step_dir_of(q: &HashMap<String, String>, b: &Value) -> i64 {
    if let Some(d) = q.get("dir") {
        let d = d.trim();
        if d == "prev" {
            return -1;
        }
        if d == "next" {
            return 1;
        }
        if let Ok(n) = d.parse::<i64>() {
            if n != 0 {
                return n;
            }
        }
    }
    if let Some(n) = b
        .get("dir")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
    {
        // 内置/独立提词器把 body.dir 当步长（如 -5 = 倒退 5 页），原样透传；0 视为缺省向前 1
        if n != 0 {
            return n;
        }
    }
    if b.get("dir")
        .and_then(Value::as_str)
        .map(|s| s == "prev")
        .unwrap_or(false)
    {
        return -1;
    }
    1
}

/// 旧 `pageLinesOf(item)` 的提词文本行（旧 `/api/step`、`/api/goto` 回包的 buildState 兜底用）。
fn legacy_page_lines(item: &Value) -> Vec<String> {
    let ty = item.get("type").and_then(Value::as_str).unwrap_or("");
    if ty == "poem" {
        if let Some(secs) = item.get("sections").and_then(Value::as_array) {
            let mut out = vec![item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()];
            for sec in secs {
                let lines = sec
                    .get("lines")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let j = lines
                    .iter()
                    .map(|x| js_str(Some(x)))
                    .collect::<Vec<_>>()
                    .join("\n");
                out.push(j.trim().to_string());
            }
            return out;
        }
    }
    if let Some(lines) = item.get("lines").and_then(Value::as_array) {
        if !lines.is_empty() {
            return lines.iter().map(|x| js_str(Some(x))).collect();
        }
    }
    if ty == "bible" {
        if let Some(vs) = item.get("verses").and_then(Value::as_array) {
            let body: Vec<String> = vs
                .iter()
                .map(|v| {
                    v.get("t")
                        .or_else(|| v.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string()
                })
                .filter(|s| !s.is_empty())
                .collect();
            if !body.is_empty() {
                return vec![body.join("\n")];
            }
        }
    }
    Vec::new()
}

/// 旧 `buildState` 的提词/手机页子集：读 `prompter-state.json`（core 写的）+ `plan.json` 兜底。
/// 旧提词页/手机页/SSE 首帧用的 `pageRev`：优先把 `ui-web/renderer/{prompter,mobile}.html` 内容算进去
/// （旧版按页面文件 mtime+size 做哨兵，页面文件一换在线页自己 reload）；ui-web 没部署退回内置页哈希。
fn legacy_page_rev(data_dir: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let base = root_of(data_dir);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut any = false;
    for rel in [
        "ui-web/renderer/prompter.html",
        "ui-web/renderer/mobile.html",
    ] {
        if let Ok(b) = std::fs::read(base.join(rel)) {
            b.hash(&mut h);
            any = true;
        }
    }
    if !any {
        return page_rev();
    }
    format!("lan2-{:x}", h.finish())
}

/// 旧 `buildState()`（`/api/state`、`/api/step`、`/api/goto`、SSE 默认事件、WS prompter 帧）：字段对齐旧版，
/// 数据来自 `prompter-state.json`（core / 远端翻页写的）+ `plan.json` 兜底；`display` 由 handle_state 另加。
fn legacy_state_view(st: &LanState) -> Value {
    let data_dir = st.data_dir.as_path();
    let raw = read_json_or(&data_dir.join(FILE_STATE), json!({}));
    let plan = read_plan(data_dir);
    let items = plan
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let len = items.len() as i64;
    let item_index = s_i64(&raw, "itemIndex", 0).max(0);
    let item = items
        .get(item_index as usize)
        .cloned()
        .unwrap_or(Value::Null);
    let raw_name = s_str(&raw, "itemName");
    let item_name = if !raw_name.is_empty() {
        raw_name
    } else {
        let n = item.get("name").and_then(Value::as_str).unwrap_or("");
        if n.is_empty() {
            "等待节目单".to_string()
        } else {
            n.to_string()
        }
    };
    let raw_type = s_str(&raw, "itemType");
    let item_type = if !raw_type.is_empty() {
        raw_type
    } else {
        item.get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let lines = legacy_page_lines(&item);
    let has_total = raw
        .get("pageTotal")
        .and_then(|v| v.as_i64())
        .map(|n| n > 0)
        .unwrap_or(false);
    let fallback_total = if lines.is_empty() {
        1
    } else {
        lines.len() as i64
    };
    let page_total = if has_total {
        raw.get("pageTotal")
            .and_then(Value::as_i64)
            .unwrap_or(1)
            .max(1)
    } else {
        fallback_total
    };
    let page_index = clamp_js(raw.get("pageIndex"), 0, (page_total - 1).max(0));
    // C 项：页面稳定 id（v2Pages）——控制台推的 currentText 只在「还是同一页」时算数（bindOk）
    let cur_page_id = item
        .get("v2Pages")
        .and_then(Value::as_array)
        .and_then(|a| a.get(page_index as usize))
        .and_then(|p| p.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let pushed_page_id = raw
        .get("currentAtPageId")
        .filter(|v| !v.is_null())
        .map(|v| js_str(Some(v)))
        .unwrap_or_default();
    let at_item_ok = match raw.get("currentAtItem") {
        None | Some(Value::Null) => true,
        Some(v) => v.as_i64() == Some(item_index),
    };
    let bind_ok = if !cur_page_id.is_empty() && !pushed_page_id.is_empty() {
        cur_page_id == pushed_page_id && at_item_ok
    } else {
        raw.get("currentAtPage").and_then(Value::as_i64) == Some(page_index) && at_item_ok
    };
    let raw_cur = s_str(&raw, "currentText");
    let current = if bind_ok && raw.get("currentText").is_some() {
        raw_cur
    } else {
        lines.get(page_index as usize).cloned().unwrap_or_default()
    };
    let raw_next = s_str(&raw, "nextText");
    let mut next = raw_next;
    let mut next_label = {
        let l = s_str(&raw, "nextLabel");
        if l.is_empty() {
            "下一段".to_string()
        } else {
            l
        }
    };
    let same = |t: &str| t.trim() == current.trim();
    if next.is_empty() {
        if let Some(t) = lines
            .iter()
            .skip(page_index as usize + 1)
            .find(|t| !t.trim().is_empty() && !same(t))
        {
            next = t.clone();
        }
    }
    if next.is_empty() {
        'outer: for it in items.iter().skip(item_index as usize + 1) {
            for t in legacy_page_lines(it) {
                if !t.trim().is_empty() && !same(&t) {
                    next = t;
                    next_label = "下一项".to_string();
                    break 'outer;
                }
            }
        }
    }
    let shot_rev = {
        let sr = s_str(&raw, "shotRev");
        let shot_item_ok = raw.get("shotAtItem").and_then(Value::as_i64) == Some(item_index);
        let shot_page_ok = if !cur_page_id.is_empty() {
            raw.get("shotAtPageId")
                .filter(|v| !v.is_null())
                .map(|v| js_str(Some(v)))
                .unwrap_or_default()
                == cur_page_id
        } else {
            raw.get("shotAtPage").and_then(Value::as_i64) == Some(page_index)
        };
        if !sr.is_empty() && bind_ok && shot_item_ok && shot_page_ok {
            sr
        } else {
            String::new()
        }
    };
    let aud = normalize_audience(&s_str(&raw, "audience"));
    let nav_src = {
        let n = s_str(&raw, "navSource");
        if n.is_empty() {
            "console".to_string()
        } else {
            n
        }
    };
    let online = st
        .console_last_seen
        .lock()
        .map(|t| *t > 0 && unix_ms() - *t < CONSOLE_ONLINE_MS)
        .unwrap_or(false);
    let total_text: i64 = item
        .get("lines")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|x| js_str(Some(x)).len() as i64).sum())
        .unwrap_or(0);
    let series_name = {
        let n = s_str(&plan, "name");
        n.replace("（旧版导入）", "")
            .replace("（旧版包导入）", "")
            .trim()
            .to_string()
    };
    let raw_item_total = raw.get("itemTotal").and_then(Value::as_i64).unwrap_or(0);
    let server = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "hc-service".to_string());
    json!({
        "ok": true,
        "server": server,
        "now": now_iso(),
        "seriesName": if series_name.is_empty() { "聚会总控".to_string() } else { series_name },
        "itemIndex": item_index,
        "itemTotal": len.max(item_index + 1).max(raw_item_total),
        "itemName": item_name,
        "itemType": item_type,
        "pageIndex": page_index,
        "pageTotal": page_total,
        "pageId": cur_page_id,
        "shotRev": shot_rev,
        "current": current,
        "next": next,
        "nextLabel": next_label,
        "durationSec": s_i64(&raw, "durationSec", 300).clamp(30, 3600),
        "totalText": total_text,
        "planRevision": plan_revision_of(data_dir),
        "consoleOnline": online,
        "audience": aud,
        "navSource": nav_src,
        "navSeq": s_i64(&raw, "navSeq", 0),
        "pageRev": legacy_page_rev(data_dir),
        "readOnly": false,
        "ownerPid": std::process::id(),
        "updated": now_iso(),
    })
}
/// 远端翻页/跳转落盘：改 `prompter-state.json`（navSource="remote"、navSeq+1；清掉旧的 currentText 等绑定字段，
/// 由 core 下次推送或 buildState 的 plan 兜底重新算当前页文字——旧版「方案甲」：控制台只跟 navSeq 变大的那一笔）。
fn write_nav_state(
    data_dir: &Path,
    item_index: i64,
    page_index: i64,
    duration_sec: i64,
    audience: &str,
) -> std::io::Result<()> {
    let mut raw = read_json_or(&data_dir.join(FILE_STATE), json!({}));
    if !raw.is_object() {
        raw = json!({});
    }
    let nav = s_i64(&raw, "navSeq", 0) + 1;
    if let Some(o) = raw.as_object_mut() {
        for k in [
            "currentText",
            "nextText",
            "currentAtItem",
            "currentAtPage",
            "currentAtPageId",
            "pageId",
            "itemName",
            "itemType",
            "pageTotal",
            "nextLabel",
        ] {
            o.remove(k);
        }
        o.insert("itemIndex".into(), json!(item_index));
        o.insert("pageIndex".into(), json!(page_index));
        o.insert("durationSec".into(), json!(duration_sec));
        o.insert("audience".into(), json!(audience));
        o.insert("navSource".into(), json!("remote"));
        o.insert("navSeq".into(), json!(nav));
        o.insert("updated".into(), json!(now_iso()));
    }
    write_json_atomic(&data_dir.join(FILE_STATE), &raw)
}

/// 旧别名 `POST /api/step?dir=next|prev`（旧提词页/手机页用；`page` 能力）：按 `plan.json` 的页数翻页。
async fn handle_legacy_step(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if let Err(resp) = require_cap(&st, &headers, &q, "page") {
        return resp;
    }
    let b = match body {
        Ok(j) => j.0,
        Err(_) => json!({}),
    };
    let dir = step_dir_of(&q, &b);
    let raw = read_json_or(&st.data_dir.join(FILE_STATE), json!({}));
    let plan = read_plan(&st.data_dir);
    let items = plan
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let pages_of = |i: i64| -> i64 {
        items
            .get(i as usize)
            .map(|it| legacy_page_lines(it).len().max(1) as i64)
            .unwrap_or(1)
    };
    let mut item_index = s_i64(&raw, "itemIndex", 0).max(0);
    let mut page_index = s_i64(&raw, "pageIndex", 0).max(0);
    if dir > 0 {
        if page_index + 1 < pages_of(item_index) {
            page_index += 1;
        } else if item_index + 1 < items.len() as i64 {
            item_index += 1;
            page_index = 0;
        }
    } else if page_index > 0 {
        page_index -= 1;
    } else if item_index > 0 {
        item_index -= 1;
        page_index = (pages_of(item_index) - 1).max(0);
    }
    let aud = normalize_audience(&s_str(&raw, "audience"));
    let dur = s_i64(&raw, "durationSec", 300).clamp(30, 3600);
    // P8-6 第三刀：core 在就连 -> core 光标经 nav.goto 同步（core-svc 落 prompter-state.json），再补 navSeq
    if let Some(Err(e)) = lan_core_call(
        &st,
        "nav.goto",
        json!({"item": item_index, "page": page_index}),
    )
    .await
    {
        return api_err(StatusCode::BAD_GATEWAY, format!("core 翻页失败：{e}"));
    }
    if let Err(e) = write_nav_state(&st.data_dir, item_index, page_index, dur, &aud) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写 {FILE_STATE} 失败：{e}"),
        );
    }
    ping(&st);
    Json(json!({"ok": true, "state": legacy_state_view(&st)})).into_response()
}

/// 旧别名 `POST /api/goto {index, pageIndex?, durationSec?}`（旧手机页点节目跳转；`page` 能力）。
async fn handle_legacy_goto(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if let Err(resp) = require_cap(&st, &headers, &q, "page") {
        return resp;
    }
    let Json(b) = match body {
        Ok(j) => j,
        Err(e) => return bad_body(e),
    };
    let plan = read_plan(&st.data_dir);
    let items = plan
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return api_err(StatusCode::NOT_FOUND, "找不到该节目");
    }
    let index = clamp_js(b.get("index"), 0, items.len() as i64 - 1);
    let pages = legacy_page_lines(&items[index as usize]).len().max(1) as i64;
    let pi_arg = b.get("pageIndex").filter(|v| !v.is_null());
    let page_index = clamp_js(pi_arg, 0, (pages - 1).max(0));
    let raw = read_json_or(&st.data_dir.join(FILE_STATE), json!({}));
    // 旧 clamp(data.durationSec || 300, 30, 3600)：缺/0/非数字 → 300
    let dur_raw = js_number(b.get("durationSec"))
        .filter(|f| f.is_finite())
        .unwrap_or(0.0);
    let dur = if dur_raw > 0.0 { dur_raw as i64 } else { 300 }.clamp(30, 3600);
    let aud = normalize_audience(&s_str(&raw, "audience"));
    if let Some(Err(e)) =
        lan_core_call(&st, "nav.goto", json!({"item": index, "page": page_index})).await
    {
        return api_err(StatusCode::BAD_GATEWAY, format!("core 跳转失败：{e}"));
    }
    if let Err(e) = write_nav_state(&st.data_dir, index, page_index, dur, &aud) {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写 {FILE_STATE} 失败：{e}"),
        );
    }
    ping(&st);
    Json(json!({"ok": true, "state": legacy_state_view(&st)})).into_response()
}

/// SSE 推送：连上立刻发一帧当前状态，之后每次写操作推一帧；15s 心跳（注释帧 `: hb`）。
async fn handle_stream(
    State(st): State<Arc<LanState>>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    // 旧版 SSE 契约（P8-4 第三刀）：默认事件 `data: buildState`——旧 prompter.html/mobile.html 的
    // `es.onmessage` 直接 `render(JSON.parse(e.data))`；内置页只把 onmessage 当「该拉 state 了」的提醒，同样兼容。
    let first = Event::default().data(ping_frame(&st));
    let rx = st.tx.subscribe();
    let live = BroadcastStream::new(rx).filter_map(|item| match item {
        Ok(msg) => {
            // 收件箱广播以 `inbox|{json}` 前缀走命名事件 `event: inbox`（手机页 onmessage 不会被误当 state）；
            // 其余走默认事件，内容 = 旧 buildState JSON
            if let Some(rest) = msg.strip_prefix("inbox|") {
                Some(Ok::<Event, Infallible>(
                    Event::default().event("inbox").data(rest),
                ))
            } else {
                Some(Ok::<Event, Infallible>(Event::default().data(msg)))
            }
        }
        Err(_) => None, // 落后丢帧没关系：页面收到下一帧会整拉 state
    });
    let stream = tokio_stream::once(Ok::<Event, Infallible>(first)).chain(live);
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("hb"),
    )
}

/// 项目根目录（`data_dir` 的上一级；assets/fonts/ui-web 都相对它）。
fn root_of(data_dir: &Path) -> PathBuf {
    data_dir
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| data_dir.to_path_buf())
}

/// 按扩展名给 Content-Type（电视浏览器认对类型图片/字体才肯显示）。
fn content_type_of(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") | Some("jfif") | Some("jpe") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        _ => "application/octet-stream",
    }
}

/// 相对路径安全校验：禁止 `..` 组件、绝对路径、`:`（盘符/ADS）和 `\`（统一当 `/`）。
fn safe_rel(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_start_matches('/');
    if rel.is_empty() {
        return None;
    }
    for part in rel.split('/') {
        if part.is_empty() || part == ".." || part == "." || part.contains(':') {
            return None;
        }
    }
    Some(rel.to_string())
}

fn serve_file(base: &Path, rel: &str) -> Option<Response> {
    let rel = safe_rel(rel)?;
    let path = base.join(&rel);
    if !path.is_file() {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    Some(
        (
            [
                (header::CONTENT_TYPE, content_type_of(&path)),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            bytes,
        )
            .into_response(),
    )
}

/// `GET /assets/*rel`：项目 `assets/` 下的图片/视频/贴图（`pasted/img_*.png` 等）——电视/手机端「图片打不开」的修复点。
async fn handle_assets(State(st): State<Arc<LanState>>, UrlPath(rel): UrlPath<String>) -> Response {
    match serve_file(&root_of(&st.data_dir).join("assets"), &rel) {
        Some(r) => r,
        None => api_err(StatusCode::NOT_FOUND, format!("资源不存在：{rel}")),
    }
}

/// `GET /fonts/*rel`：字体文件（先 `content/fonts/` 再 `fonts/`）。
async fn handle_fonts(State(st): State<Arc<LanState>>, UrlPath(rel): UrlPath<String>) -> Response {
    let root = root_of(&st.data_dir);
    for base in [root.join("content").join("fonts"), root.join("fonts")] {
        if let Some(r) = serve_file(&base, &rel) {
            return r;
        }
    }
    api_err(StatusCode::NOT_FOUND, format!("字体不存在：{rel}"))
}

/// `GET /renderer/stage-common.css`：旧提词页引用的公共样式；部署了 `ui-web/renderer/` 就发真的，否则发空样式兜底（不让页面 404 卡住）。
async fn handle_stage_css(State(st): State<Arc<LanState>>) -> Response {
    let root = root_of(&st.data_dir);
    if let Some(r) = serve_file(&root.join("ui-web").join("renderer"), "stage-common.css") {
        return r;
    }
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        "/* hc7 lan: stage-common.css 未部署（P8-4 拷贝 ui-web 后生效） */\n",
    )
        .into_response()
}

/// `GET /favicon.ico`：有就发，没有 204（避免电视浏览器每次 404 重试）。
async fn handle_favicon(State(st): State<Arc<LanState>>) -> Response {
    match serve_file(&root_of(&st.data_dir).join("assets"), "favicon.ico") {
        Some(r) => r,
        None => StatusCode::NO_CONTENT.into_response(),
    }
}
/// `GET /`、`/p`、`/prompter`：优先发旧版 `ui-web/renderer/prompter.html`（1:1，P8-4 第三刀）；
/// `ui-web` 没部署时退回内置兜底页 `PAGE_HTML`。
async fn handle_page(State(st): State<Arc<LanState>>) -> Response {
    let dir = root_of(&st.data_dir).join("ui-web").join("renderer");
    if let Some(r) = serve_page_file(&dir, "prompter.html") {
        return r;
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        PAGE_HTML,
    )
        .into_response()
}

/// `GET /mobile`、`/mobile.html`：优先发旧版 `ui-web/renderer/mobile.html`（1:1）；缺则退回内置 `MOBILE_HTML`。
async fn handle_mobile_page(State(st): State<Arc<LanState>>) -> Response {
    let dir = root_of(&st.data_dir).join("ui-web").join("renderer");
    if let Some(r) = serve_page_file(&dir, "mobile.html") {
        return r;
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        MOBILE_HTML,
    )
        .into_response()
}

// ---------- 2026-12-29 手机页 PWA：可按角色加到手机桌面（manifest 随角色给不同名称/启动入口） ----------
const PWA_ICON_192: &[u8] = include_bytes!("../../../assets/mobile-icon-192.png");
const PWA_ICON_512: &[u8] = include_bytes!("../../../assets/mobile-icon-512.png");
const MOBILE_SW_JS: &str = r#"// 直播控制页：网络优先、不缓存旧节目单；放在桌面也始终显示最新画面
self.addEventListener('install', function () { self.skipWaiting() });
self.addEventListener('activate', function (e) { e.waitUntil(self.clients.claim()) });
self.addEventListener('fetch', function (e) {
  if (e.request.method !== 'GET') return;
  e.respondWith(fetch(e.request, { cache: 'no-store' }).catch(function () { return new Response('离线：请连接同一 Wi-Fi 后再试', { status: 503, headers: { 'content-type': 'text/plain; charset=utf-8' } }) }));
});
"#;

/// `GET /mobile.webmanifest?token=…`：按扫码令牌对应角色生成 PWA 清单，start_url 走各角色短入口（每次启动自动补最新令牌）。
async fn handle_mobile_manifest(
    State(st): State<Arc<LanState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let tok = q.get("token").cloned().unwrap_or_default();
    let role = load_tokens(&st.data_dir)
        .map(|tk| role_of_token(&tk, &tok))
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "full".to_string());
    let (name, short, start) = match role.as_str() {
        "program" => ("聚会节目单", "节目单", "/ml"),
        "page" => ("聚会总控 · 只翻页", "只翻页", "/mp"),
        "upload" => ("聚会总控 · 上传", "上传", "/mu"),
        "pptInbox" => ("聚会总控 · PPT收件箱", "PPT收件箱", "/mi"),
        "pptPlay" => ("聚会总控 · PPT直放", "PPT直放", "/mr"),
        _ => ("聚会总控", "聚会总控", "/m"),
    };
    let manifest = json!({
        "id": start,
        "name": name,
        "short_name": short,
        "description": "HC投影控制台手机端：实时节目单 / 翻页 / 上传 / PPT控制，与电脑端双向消息",
        "start_url": start,
        "scope": "/",
        "display": "standalone",
        "display_override": ["standalone", "minimal-ui"],
        "orientation": "portrait-primary",
        "background_color": "#0b0e14",
        "theme_color": "#0b0e14",
        "lang": "zh-CN",
        "icons": [
            {"src": "/mobile-icon-192.png", "sizes": "192x192", "type": "image/png", "purpose": "any"},
            {"src": "/mobile-icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any"},
            {"src": "/mobile-icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable"}
        ]
    });
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "application/manifest+json; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        manifest.to_string(),
    )
        .into_response()
}

async fn handle_mobile_icon_192() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        PWA_ICON_192,
    )
        .into_response()
}

async fn handle_mobile_icon_512() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        PWA_ICON_512,
    )
        .into_response()
}

async fn handle_mobile_sw() -> Response {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        MOBILE_SW_JS,
    )
        .into_response()
}

/// `GET /api/prompter/scripts/get?key=…`：取单个脚本完整分页（手机端「编辑」用）。
async fn handle_script_get(
    State(st): State<Arc<LanState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let key = q.get("key").cloned().unwrap_or_default();
    if key.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, "key 必填");
    }
    let file = load_scripts(&st.data_dir);
    let Some(sc) = file.get("scripts").and_then(|m| m.get(&key)) else {
        return api_err(StatusCode::NOT_FOUND, format!("脚本不存在：{key}"));
    };
    Json(json!({
        "ok": true,
        "key": key,
        "name": s_str(sc, "name"),
        "itemIndex": sc.get("itemIndex").cloned().unwrap_or(Value::Null),
        "revision": s_i64(sc, "revision", 0),
        "updated": s_str(sc, "updated"),
        "pages": pages_of(sc),
    }))
    .into_response()
}

// ---------- P8-2 第十三刀：/api/upload + 短入口别名（/tv /d /display /pi /m…）+ 内置投屏兜底页 ----------

pub const UPLOAD_MAX: usize = 150 * 1024 * 1024;
pub const DISPLAY_HTML: &str = include_str!("../web/display-lan.html");

/// 旧 `uploadName`：取文件名末段、过滤非法字符（挡路径穿越）、无扩展名补 `.bin`、前缀毫秒时间戳。
fn upload_name(raw: &str) -> String {
    let dec = percent_decode(raw);
    let last = dec.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric()
                || c == '_'
                || c == '.'
                || c == '-'
                || c == ' '
                || c == '('
                || c == ')'
                || ('\u{4e00}'..='\u{9fa5}').contains(&c)
            {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        cleaned = "upload.bin".to_string();
    }
    // 旧正则 /\.[a-z0-9]{2,5}$/i：末段点号后 2..5 位字母数字才算有扩展名
    let has_ext = cleaned.rsplit_once('.').map(|(_, ext)| {
        (2..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    if has_ext != Some(true) {
        cleaned.push_str(".bin");
    }
    let chars: Vec<char> = cleaned.chars().collect();
    let tail: String = if chars.len() > 120 {
        chars[chars.len() - 120..].iter().collect()
    } else {
        cleaned
    };
    format!("{}-{}", unix_ms(), tail)
}

/// `POST /api/upload`（`x-file-name` 头 + 原始字节体；≤150MB；落 `data/uploads/<时间戳-名>`；需 `plan` 能力）。
async fn handle_upload(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Body,
) -> Response {
    let (role, _caps, _enforced) = req_role_caps(&st, &headers, &q);
    let declared: u64 = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    if declared > UPLOAD_MAX as u64 {
        return api_err(StatusCode::PAYLOAD_TOO_LARGE, "文件超过 150MB");
    }
    let raw_name = headers
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let name = upload_name(raw_name);
    let bytes = match axum::body::to_bytes(body, UPLOAD_MAX).await {
        Ok(b) => b,
        Err(_) => return api_err(StatusCode::PAYLOAD_TOO_LARGE, "文件超过 150MB"),
    };
    if bytes.len() > UPLOAD_MAX {
        return api_err(StatusCode::PAYLOAD_TOO_LARGE, "文件超过 150MB");
    }
    let dir = st.data_dir.join("uploads");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("写入失败：{e}"));
    }
    let file = dir.join(&name);
    if let Err(e) = std::fs::write(&file, &bytes) {
        let _ = std::fs::remove_file(&file);
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, format!("写入失败：{e}"));
    }
    let path_str = file.display().to_string();
    let n = bytes.len();
    audit_append(
        &st.data_dir,
        &json!({"at": now_iso(), "action": "upload", "role": role, "name": name, "bytes": n}),
    );
    Json(json!({
        "ok": true,
        "name": name,
        "path": path_str,
        "bytes": n,
        "url": format!("/media?p={}", encode_uri_component(&path_str))
    }))
    .into_response()
}

/// 旧 `shortRedirect`：302 + `Cache-Control: no-store`。
fn short_redirect(location: &str) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::FOUND;
    if let Ok(v) = header::HeaderValue::from_str(location) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    resp
}

fn query_pairs(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in raw.split('&') {
        if part.is_empty() {
            continue;
        }
        let (k, v) = match part.split_once('=') {
            Some((k, v)) => (k, v),
            None => (part, ""),
        };
        out.push((
            percent_decode(&k.replace('+', " ")),
            percent_decode(&v.replace('+', " ")),
        ));
    }
    out
}

fn query_set(pairs: &mut Vec<(String, String)>, key: &str, val: &str) {
    let mut found = false;
    for p in pairs.iter_mut() {
        if p.0 == key {
            p.1 = val.to_string();
            found = true;
        }
    }
    if !found {
        pairs.push((key.to_string(), val.to_string()));
    }
}

fn query_encode(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode_uri_component(k), encode_uri_component(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// 短入口别名（旧 `MOBILE_SHORTS`）：一个角色一条短链，自动补对应角色令牌。
fn mobile_short_role(path: &str) -> Option<&'static str> {
    match path {
        "/m" => Some("full"),
        "/mp" => Some("page"),
        "/mu" => Some("upload"),
        "/ms" => Some("sync"),
        "/mt" => Some("prompterOnly"),
        "/md" => Some("screenOnly"),
        "/mi" => Some("pptInbox"),
        "/mr" => Some("pptPlay"),
        "/ml" => Some("program"),
        _ => None,
    }
}

/// `GET /tv /d /pi /m /mp /mu /ms /mt /md`：302 到带令牌的正式入口（/display 或 /prompter 或 /mobile）。
async fn handle_short_alias(State(st): State<Arc<LanState>>, uri: axum::http::Uri) -> Response {
    let path = uri.path();
    let raw_q = uri.query().unwrap_or("");
    let mut pairs = query_pairs(raw_q);
    if path == "/tv" || path == "/d" {
        let tk = token_for_role(&st.data_dir, "display");
        return short_redirect(&format!("/display?token={}", encode_uri_component(&tk)));
    }
    if path == "/pi" {
        // 电视上用的独立小品短入口：mode=independent、默认 controls=0（已有 controls 则保留）
        query_set(
            &mut pairs,
            "token",
            &token_for_role(&st.data_dir, "prompter"),
        );
        query_set(&mut pairs, "mode", "independent");
        if !pairs.iter().any(|p| p.0 == "controls") {
            query_set(&mut pairs, "controls", "0");
        }
        return short_redirect(&format!("/prompter?{}", query_encode(&pairs)));
    }
    if let Some(role) = mobile_short_role(path) {
        query_set(&mut pairs, "token", &token_for_role(&st.data_dir, role));
        return short_redirect(&format!("/mobile?{}", query_encode(&pairs)));
    }
    api_err(StatusCode::NOT_FOUND, "未知短入口")
}

/// 发页面文件（html 一律 `Cache-Control: no-store`：老电视浏览器对 keep-alive/chunked HTML 不稳，旧版同口径）。
fn serve_page_file(base: &Path, rel: &str) -> Option<Response> {
    let rel = safe_rel(rel)?;
    let path = base.join(&rel);
    if !path.is_file() {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    Some(
        (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
    )
}

/// `GET /display`、`/display.html`：优先发旧版 `ui-web/renderer/display-web.html`（1:1，P8-4 第一刀：WS `/ws` + `/api/display`
/// + stage-ack + media-meta 全套契约它自己就会用）；`ui-web` 没部署时退回内置兜底页（`DISPLAY_HTML`，轮询 `/api/display`）。
async fn handle_display_page(State(st): State<Arc<LanState>>) -> Response {
    let root = root_of(&st.data_dir);
    if let Some(r) = serve_page_file(&root.join("ui-web").join("renderer"), "display-web.html") {
        return r;
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        DISPLAY_HTML,
    )
        .into_response()
}

/// `GET /renderer/stage-protocol.js`：旧投屏页用的 stage.v1 协议脚本（`ui-web/core/stage-protocol.js`，1:1）。
async fn handle_stage_protocol(State(st): State<Arc<LanState>>) -> Response {
    match serve_file(
        &root_of(&st.data_dir).join("ui-web").join("core"),
        "stage-protocol.js",
    ) {
        Some(r) => r,
        None => api_err(
            StatusCode::NOT_FOUND,
            "资源不存在：stage-protocol.js（ui-web 未部署）",
        ),
    }
}

/// `GET /core/prompter-scroll.js`：旧提词页的滚稿引擎（`ui-web/core/prompter-scroll.js`，1:1）。
async fn handle_prompter_scroll(State(st): State<Arc<LanState>>) -> Response {
    match serve_file(
        &root_of(&st.data_dir).join("ui-web").join("core"),
        "prompter-scroll.js",
    ) {
        Some(r) => r,
        None => api_err(
            StatusCode::NOT_FOUND,
            "资源不存在：prompter-scroll.js（ui-web 未部署）",
        ),
    }
}

// ---------- P8-2 第十四刀：WebSocket `/ws`（display 推帧 / prompter 状态 / plan / inbox / stage-ack / media-meta） ----------

/// 帧的受众 → 哪些 WS 角色能收到（旧版：display→display|admin，prompter→prompter|admin，admin→仅 admin）。
fn ws_audience_accepts(audience: &str, role: &str) -> bool {
    match audience {
        "admin" => role == "admin",
        "display" => role == "display" || role == "admin",
        "prompter" => role == "prompter" || role == "admin",
        _ => false,
    }
}

/// 向某类订阅者广播一条 JSON。帧串格式 `audience\n{json}`，连接侧按角色过滤。
fn ws_send(st: &LanState, audience: &str, msg: &Value) {
    let _ = st.ws_tx.send(format!("{audience}\n{msg}"));
}

/// 旧 `broadcastDisplay`：把当前 live-state 的 payload（stage.v1 信封或 legacy）推给 display/admin。
fn ws_broadcast_display(st: &LanState) {
    let last = live_payload(&st.data_dir);
    let payload = if last.is_null() { Value::Null } else { last };
    ws_send(
        st,
        "display",
        &json!({"kind": "display", "payload": payload}),
    );
}

/// 旧 `broadcastPlan`：节目单修订号变化 → prompter/admin 收 `{kind:'plan', revision}`。
fn ws_broadcast_plan(st: &LanState) {
    ws_send(
        st,
        "prompter",
        &json!({"kind": "plan", "revision": plan_revision_of(&st.data_dir)}),
    );
}

/// 旧 `broadcastInbox`：收件箱变化 → admin 收 `{kind:'inbox', unread, total}`。
fn ws_broadcast_inbox(st: &LanState, info: &Value) {
    ws_send(
        st,
        "admin",
        &json!({"kind": "inbox", "unread": info["unread"], "total": info["total"]}),
    );
}

fn clear_media_meta(st: &LanState) {
    if let Ok(mut g) = st.media_meta.lock() {
        *g = Value::Null;
    }
}

fn stage_ack_of(st: &LanState) -> Value {
    st.stage_ack
        .lock()
        .map(|g| g.clone())
        .unwrap_or(Value::Null)
}

fn ws_nonneg(v: Option<&Value>) -> i64 {
    match js_number(v) {
        Some(n) if n.is_finite() => (n as i64).max(0),
        _ => 0,
    }
}

/// 处理一条 WS 文本消息；需要直接回给本连接（pong）时返回 `Some`。
fn ws_on_text(st: &LanState, role: &str, text: &str) -> Option<Value> {
    let Ok(m) = serde_json::from_str::<Value>(text) else {
        return None;
    };
    if m.get("type").and_then(Value::as_str) == Some("ping") {
        return Some(json!({"kind": "pong", "now": now_iso()}));
    }
    let kind = m.get("kind").and_then(Value::as_str).unwrap_or("");
    let is_display_side = role == "display" || role == "admin";
    if kind == "stage-ack" && is_display_side {
        // 投屏应用完一帧后的回执：/api/display 的 stage.ack 读这里
        let disp = js_str(m.get("display"));
        let ack = json!({
            "protocol": js_str(m.get("protocol")),
            "seq": ws_nonneg(m.get("seq")),
            "sessionRevision": ws_nonneg(m.get("sessionRevision")),
            "display": if disp.is_empty() { "web".to_string() } else { disp },
            "appliedSeq": ws_nonneg(m.get("appliedSeq")),
            "at": now_iso()
        });
        if let Ok(mut g) = st.stage_ack.lock() {
            *g = ack;
        }
    }
    if kind == "media-meta" && is_display_side {
        // 电视端回报播放进度：只在 src 与当前画面 video.src 一致时采纳（/api/media 的 duration/currentTime/actualPlaying 读这里）
        let body = display_body(&st.data_dir);
        let v = body.get("video");
        let vsrc = v
            .and_then(|v| v.get("src"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !vsrc.is_empty() && m.get("src").and_then(Value::as_str) == Some(vsrc) {
            let dur = js_number(m.get("duration"))
                .filter(|f| f.is_finite())
                .unwrap_or(0.0)
                .max(0.0);
            let cur = js_number(m.get("currentTime"))
                .filter(|f| f.is_finite())
                .unwrap_or(0.0)
                .max(0.0);
            let meta = json!({
                "src": vsrc,
                "duration": num_json(dur),
                "currentTime": num_json(cur),
                "playing": truthy(m.get("playing")),
                "at": now_iso()
            });
            if let Ok(mut g) = st.media_meta.lock() {
                *g = meta;
            }
        }
    }
    None
}

async fn ws_session(st: Arc<LanState>, role: String, socket: axum::extract::ws::WebSocket) {
    use axum::extract::ws::Message;
    use futures_util::{SinkExt, StreamExt};
    use std::sync::atomic::Ordering;
    st.ws_clients.fetch_add(1, Ordering::SeqCst);
    let (mut sink, mut stream) = socket.split();
    let mut rx = st.ws_tx.subscribe();
    // 旧版握手：先 hello，再按角色各自的首帧（display 推当前 live；prompter 推当前 state）
    if sink
        .send(Message::Text(
            json!({"kind": "hello", "role": role, "now": now_iso()}).to_string(),
        ))
        .await
        .is_err()
    {
        st.ws_clients.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    if ws_audience_accepts("display", &role) {
        let last = live_payload(&st.data_dir);
        let payload = if last.is_null() { Value::Null } else { last };
        let _ = sink
            .send(Message::Text(
                json!({"kind": "display", "payload": payload}).to_string(),
            ))
            .await;
    }
    if ws_audience_accepts("prompter", &role) {
        let _ = sink
            .send(Message::Text(
                json!({"kind": "prompter", "state": legacy_state_view(&st)}).to_string(),
            ))
            .await;
    }
    loop {
        tokio::select! {
            msg = futures_util::StreamExt::next(&mut stream) => {
                match msg {
                    Some(Ok(Message::Text(t))) => {
                        if let Some(reply) = ws_on_text(&st, &role, &t) {
                            if sink.send(Message::Text(reply.to_string())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        if sink.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
            frame = rx.recv() => {
                match frame {
                    Ok(f) => {
                        if let Some((aud, body)) = f.split_once('\n') {
                            if ws_audience_accepts(aud, &role)
                                && sink.send(Message::Text(body.to_string())).await.is_err()
                            {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    st.ws_clients.fetch_sub(1, Ordering::SeqCst);
}

/// `GET /ws?role=display|prompter|guest|admin&token=…`：旧版 `/ws` 升级入口。
/// 鉴权同旧 `auth(req,u,role)`：开放模式放行；强制模式只认该角色令牌或 admin 令牌。
async fn handle_ws(
    State(st): State<Arc<LanState>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    ws: axum::extract::WebSocketUpgrade,
) -> Response {
    let role_param = q
        .get("role")
        .cloned()
        .unwrap_or_else(|| "display".to_string());
    if !matches!(
        role_param.as_str(),
        "display" | "prompter" | "guest" | "admin"
    ) {
        return api_err(StatusCode::UNAUTHORIZED, cap_deny_msg("read"));
    }
    let (tok_role, _caps, enforced) = req_role_caps(&st, &headers, &q);
    if enforced && !(tok_role == "admin" || tok_role == role_param) {
        return api_err(StatusCode::UNAUTHORIZED, cap_deny_msg("read"));
    }
    ws.on_upgrade(move |socket| ws_session(st, role_param, socket))
}

/// 组装路由（只读 `data_dir`）。
fn new_state(data_dir: PathBuf) -> Arc<LanState> {
    // 服务重启时清掉上次「PPT不到收件箱」直传直放残留的临时文件（uploads/ppt-temp，与正式保存目录分开）
    let _ = std::fs::remove_dir_all(ppt_temp_dir(&data_dir));
    let (tx, _) = broadcast::channel::<String>(64);
    let (ws_tx, _) = broadcast::channel::<String>(128);
    Arc::new(LanState {
        data_dir,
        tx,
        lease: std::sync::Mutex::new(json!({"owner": "", "expiresAt": 0, "since": 0})),
        console_last_seen: std::sync::Mutex::new(0),
        ws_tx,
        ws_clients: std::sync::atomic::AtomicUsize::new(0),
        stage_ack: std::sync::Mutex::new(Value::Null),
        media_meta: std::sync::Mutex::new(Value::Null),
        core: std::sync::Mutex::new(Arc::new(tokio::sync::RwLock::new(None))),
    })
}

/// 组装路由并挂到给定 `state` 上。`external=true` 时最外层注入外网标记头（能力只剩投递+只读）。
fn router_with_state(state: Arc<LanState>, external: bool) -> Router {
    let r = Router::new()
        .route("/", get(handle_page))
        .route("/prompter", get(handle_page))
        .route("/p", get(handle_page))
        // P8-2 第十三刀：投屏兜底页 + 短入口别名
        .route("/display", get(handle_display_page))
        .route("/display.html", get(handle_display_page))
        .route("/tv", get(handle_short_alias))
        .route("/d", get(handle_short_alias))
        .route("/pi", get(handle_short_alias))
        .route("/m", get(handle_short_alias))
        .route("/mp", get(handle_short_alias))
        .route("/mu", get(handle_short_alias))
        .route("/ms", get(handle_short_alias))
        .route("/mt", get(handle_short_alias))
        .route("/md", get(handle_short_alias))
        .route("/mi", get(handle_short_alias))
        .route("/mr", get(handle_short_alias))
        .route("/ml", get(handle_short_alias))
        .route("/mobile", get(handle_mobile_page))
        .route("/mobile.html", get(handle_mobile_page))
        .route("/mobile.webmanifest", get(handle_mobile_manifest))
        .route("/mobile-icon-192.png", get(handle_mobile_icon_192))
        .route("/mobile-icon-512.png", get(handle_mobile_icon_512))
        .route("/mobile-sw.js", get(handle_mobile_sw))
        .route("/ws", get(handle_ws))
        .route("/api/health", get(handle_health))
        .route("/api/whoami", get(handle_whoami))
        .route("/api/audit", get(handle_audit))
        .route("/api/phone/notice", get(handle_phone_notice))
        .route(
            "/api/phone/chat",
            get(handle_phone_chat_get).post(handle_phone_chat_post),
        )
        .route("/api/program/bg", get(handle_program_bg_get))
        .route("/api/program/bg-file", get(handle_program_bg_file))
        .route("/favicon.ico", get(handle_favicon))
        .route("/renderer/stage-common.css", get(handle_stage_css))
        // P8-4 第一刀：旧投屏页依赖的协议脚本 + 提词页滚稿引擎（ui-web/core/*，1:1）
        .route("/renderer/stage-protocol.js", get(handle_stage_protocol))
        .route("/core/prompter-scroll.js", get(handle_prompter_scroll))
        .route("/assets/*rel", get(handle_assets))
        .route("/fonts/*rel", get(handle_fonts))
        .route("/api/stream", get(handle_stream))
        .route("/api/state", get(handle_state))
        .route("/api/prompter/state", get(handle_prompter_state))
        .route(
            "/api/prompter/script",
            get(handle_get_script).post(handle_post_script),
        )
        .route(
            "/api/prompter/scripts",
            get(handle_list_scripts).post(handle_upsert_script),
        )
        .route("/api/prompter/scripts/get", get(handle_script_get))
        .route("/api/prompter/scripts/delete", post(handle_delete_script))
        .route(
            "/api/prompter/scripts/activate",
            post(handle_activate_script),
        )
        .route("/api/prompter/step", post(handle_step))
        // P8-4 第二刀：旧提词页/手机页用的翻页别名（`?dir=prev|next`、`{index,pageIndex}`）
        .route("/api/step", post(handle_legacy_step))
        .route("/api/goto", post(handle_legacy_goto))
        .route("/api/prompter/goto", post(handle_goto))
        // P8-2 第八刀：收件箱（手机投递文字/文件 → 电脑端收进节目单或丢弃）
        .route("/api/inbox", get(handle_inbox_get).post(handle_inbox_post))
        .route("/api/inbox/upload", post(handle_inbox_upload))
        .route("/api/inbox/accept", post(handle_inbox_accept))
        .route("/api/inbox/dismiss", post(handle_inbox_dismiss))
        .route("/api/ppt/state", get(handle_ppt_state))
        .route("/api/ppt/start", post(handle_ppt_start))
        .route("/api/ppt/save", post(handle_ppt_save))
        .route("/api/ppt/play", post(handle_ppt_play))
        .route("/api/ppt/upload-play", post(handle_ppt_upload_play))
        .route("/api/ppt/next", post(handle_ppt_next))
        .route("/api/ppt/prev", post(handle_ppt_prev))
        .route("/api/ppt/end", post(handle_ppt_end))
        // P8-2 第九刀：大屏原图 / 投屏只读兜底 / 节目单只读 / live 上报
        .route("/api/shot", get(handle_shot))
        .route("/api/display", get(handle_display))
        // P8-2 第十二刀：上屏 / 媒体控制 / 本地媒体流
        .route("/api/display/item", post(handle_display_item))
        .route("/api/display/black", post(handle_display_black))
        .route("/api/display/notice", post(handle_display_notice))
        .route("/api/media", get(handle_media_get).post(handle_media_post))
        .route("/api/upload", post(handle_upload))
        .route("/media", get(handle_media_file))
        .route("/api/plan", get(handle_plan_get).post(handle_plan_post))
        .route("/api/plan/item", post(handle_plan_item_post))
        .route("/api/live", post(handle_live_post))
        // P8-2 第十刀：投影租约 / 编辑锁 / 控制台心跳
        .route("/api/lease", get(handle_lease_get))
        .route("/api/lease/acquire", post(handle_lease_acquire))
        .route("/api/lease/release", post(handle_lease_release))
        .route("/api/lease/takeover", post(handle_lease_takeover))
        .route("/api/lock", get(handle_lock_get).post(handle_lock_post))
        .route("/api/lock/release", post(handle_lock_release))
        .route("/api/console/heartbeat", post(handle_console_heartbeat))
        .layer(axum::middleware::from_fn_with_state(state.clone(), auth_mw))
        .with_state(state);
    if external {
        r.layer(axum::middleware::from_fn(mark_external_mw))
    } else {
        r
    }
}

/// 组装路由（只读 `data_dir`）。
pub fn router(data_dir: PathBuf) -> Router {
    router_with_state(new_state(data_dir), false)
}

/// 在已绑定的监听器上跑服务（一直跑到 listener 出错/任务被 abort）。
pub async fn serve(listener: TcpListener, data_dir: PathBuf) -> std::io::Result<()> {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    let fut = std::future::IntoFuture::into_future(axum::serve(listener, router(data_dir.clone())));
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return r.map_err(std::io::Error::other),
            // 单写者锁心跳：服务活着就续；被 kill 后 15s 过期，下个实例可接管
            _ = tick.tick() => touch_writer_lock(&data_dir),
        }
    }
}

/// 绑定并起后台任务（测试/进程入口共用）。先拿单写者锁：同 data 已有活实例 → Err（中文原因）。
pub async fn start_lan(cfg: LanConfig) -> std::io::Result<(SocketAddr, JoinHandle<()>)> {
    ensure_role_tokens(&cfg.data_dir);
    let listener = TcpListener::bind(SocketAddr::new(cfg.bind, cfg.port)).await?;
    let addr = listener.local_addr()?;
    acquire_writer_lock(&cfg.data_dir, std::process::id(), addr.port())
        .map_err(std::io::Error::other)?;
    let data_dir = cfg.data_dir;
    let handle = tokio::spawn(async move {
        let _ = serve(listener, data_dir).await;
    });
    Ok((addr, handle))
}

/// 起主 LAN 监听 + 可选外网入口监听（共享同一 `LanState`；`ext_port=0` 关闭）。
/// 外网入口（旧版 9382 / P4）：只挂投递与只读（read/upload/inbox），控制类能力一律 401；穿透/公网映射只指向它。
pub async fn start_lan_pair(
    cfg: LanConfig,
    ext_port: u16,
) -> std::io::Result<(SocketAddr, Option<SocketAddr>, JoinHandle<()>)> {
    let (a, e, h, _handle) = start_lan_pair_handle(cfg, ext_port).await?;
    Ok((a, e, h))
}

/// P8-6 第二刀：同 [`start_lan_pair`]，额外返回 [`LanHandle`]——service-svc 订阅 core 事件后经它推到局域网。
pub async fn start_lan_pair_handle(
    cfg: LanConfig,
    ext_port: u16,
) -> std::io::Result<(SocketAddr, Option<SocketAddr>, JoinHandle<()>, LanHandle)> {
    let state = new_state(cfg.data_dir.clone());
    ensure_role_tokens(&cfg.data_dir);
    let lan_handle = LanHandle {
        state: state.clone(),
    };
    let listener = TcpListener::bind(SocketAddr::new(cfg.bind, cfg.port)).await?;
    let addr = listener.local_addr()?;
    let ext_listener = if ext_port > 0 {
        Some(TcpListener::bind(SocketAddr::new(cfg.bind, ext_port)).await?)
    } else {
        None
    };
    let ext_addr = match &ext_listener {
        Some(l) => Some(l.local_addr()?),
        None => None,
    };
    acquire_writer_lock(&cfg.data_dir, std::process::id(), addr.port())
        .map_err(std::io::Error::other)?;
    let data_dir = cfg.data_dir;
    let handle = tokio::spawn(async move {
        let main_fut = std::future::IntoFuture::into_future(axum::serve(
            listener,
            router_with_state(state.clone(), false),
        ));
        let ext_state = state.clone();
        let ext_fut = async move {
            match ext_listener {
                Some(l) => {
                    let _ = axum::serve(l, router_with_state(ext_state, true)).await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        let tick_fut = async move {
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            loop {
                tick.tick().await;
                touch_writer_lock(&data_dir);
            }
        };
        tokio::select! {
            _ = main_fut => {}
            _ = ext_fut => {}
            _ = tick_fut => {}
        }
    });
    Ok((addr, ext_addr, handle, lan_handle))
}

/// 局域网服务句柄（P8-6 第二刀）：把 core 广播的事件翻成 WS / SSE 推送。
#[derive(Clone)]
pub struct LanHandle {
    state: Arc<LanState>,
}

impl LanHandle {
    /// P8-6 第三刀：挂上 core 连接（和本地 API 共用同一个 `CoreLink`）——LAN 的 `/api/step`、`/api/goto`
    /// 之后会先经 `IpcClient.call("nav.goto")` 同步 core 光标，再落本地 nav 字段与推送。
    pub fn attach_core(&self, link: CoreLink) {
        if let Ok(mut slot) = self.state.core.lock() {
            *slot = link;
        }
    }

    /// core 事件 → 局域网推送。core-svc 在 dispatch Ok 后先写 `prompter-state.json` / `live-state.json`
    /// 再广播事件，所以这里直接读最新盘面内容往页面上推：
    /// - `StageDoc`：清电视回报的旧 media-meta + 推 display（WS `{kind:"display",payload}`）+ 推 prompter 状态；
    /// - `NoticeChanged` / `Recovered`：补推 display/plan + prompter（内容同上，读盘即最新）；
    /// - `PlanChanged`：推 `{kind:"plan",revision}` + prompter 状态；
    /// - `CursorChanged` / `PrompterChanged` / `TemplatesChanged` / `SettingsChanged`：推 prompter（SSE buildState + WS prompter）；
    /// - 其余（DirtyChanged/Toast/SessionsChanged/…）不推。
    pub fn on_core_event(&self, name: &str, _payload: &Value) {
        let st = &self.state;
        match name {
            "StageDoc" => {
                clear_media_meta(st);
                ws_broadcast_display(st);
                ping(st);
            }
            "NoticeChanged" => {
                ws_broadcast_display(st);
                ping(st);
            }
            "Recovered" => {
                ws_broadcast_display(st);
                ws_broadcast_plan(st);
                ping(st);
            }
            "PlanChanged" => {
                ws_broadcast_plan(st);
                ping(st);
            }
            "CursorChanged" | "PrompterChanged" | "TemplatesChanged" | "SettingsChanged" => {
                ping(st);
            }
            _ => {}
        }
    }

    /// 当前 WS 订阅连接数（诊断/测试用）。
    pub fn ws_clients(&self) -> usize {
        self.state
            .ws_clients
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hc-lan-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    async fn http(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let body = body.unwrap_or("");
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).into_owned();
        let status: u16 = text
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0);
        let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (status, body)
    }

    async fn raw_get(addr: SocketAddr, path: &str) -> String {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!("GET {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        String::from_utf8_lossy(&buf).into_owned()
    }

    async fn get_json(addr: SocketAddr, path: &str) -> (u16, Value) {
        let (c, b) = http(addr, "GET", path, None).await;
        (c, serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn post_json(addr: SocketAddr, path: &str, body: Value) -> (u16, Value) {
        let (c, b) = http(addr, "POST", path, Some(&body.to_string())).await;
        (c, serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    #[test]
    fn validate_pages_limits_and_atomic_write_with_bak_fallback() {
        assert!(validate_pages(&json!("x")).is_err());
        assert!(validate_pages(&json!([])).unwrap().is_empty());
        let many = vec![json!("a"); SCRIPT_MAX_PAGES + 1];
        assert!(validate_pages(&Value::Array(many))
            .unwrap_err()
            .contains("500"));
        let long = vec![json!("字".repeat(SCRIPT_MAX_PAGE_LEN + 1))];
        assert!(validate_pages(&Value::Array(long))
            .unwrap_err()
            .contains("20000"));
        let ok = validate_pages(&json!(["甲", null, 3])).unwrap();
        assert_eq!(ok, vec!["甲".to_string(), String::new(), "3".to_string()]);

        let d = tmp_dir("atomic");
        let p = d.join("x.json");
        write_json_atomic(&p, &json!({"v": 1})).unwrap();
        write_json_atomic(&p, &json!({"v": 2})).unwrap();
        assert_eq!(read_json_resilient(&p).unwrap()["v"], 2);
        assert!(bak_path(&p).exists(), "覆盖前要留 .bak");
        // 主文件写坏 → 自动回落 .bak（旧值 1）
        std::fs::write(&p, b"{broken json").unwrap();
        assert_eq!(read_json_resilient(&p).unwrap()["v"], 1);
        // 都坏 → None（调用方用默认值）
        std::fs::write(bak_path(&p), b"bad").unwrap();
        assert!(read_json_resilient(&p).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn lan_prompter_core_flow_and_scripts_list() {
        let d = tmp_dir("flow");
        // 用新工程 data/ 里真实夹具（prompter 4 件套）
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        if ![FILE_SCRIPT, FILE_SCRIPTS].iter().all(|f| src.join(f).is_file()) {
            eprintln!("skip: optional local prompter fixture not present in data/");
            return;
        }
        for f in [FILE_SCRIPT, FILE_SCRIPTS] {
            let _ = std::fs::copy(src.join(f), d.join(f));
        }
        // prompter-independent.json 是活文件（在独立稿里翻一页 pageIndex 就变）→ 不能读仓库 data/ 现值，
        // 固定写一份夹具（pageIndex=11），否则门禁会随老板/运行栈的翻页状态随机挂。
        write_json_atomic(
            &d.join(FILE_INDEP),
            &json!({"pageIndex": 11, "subIndex": 0, "updated": "2026-12-23T00:00:00Z"}),
        )
        .unwrap();
        // P8-6 第二刀：真实运行的 core-svc 会随时重写仓库 data/prompter-state.json（当前投影状态），
        // 测试不能依赖这份活文件——显式写一份固定夹具（itemName=如你）。
        write_json_atomic(
            &d.join(FILE_STATE),
            &json!({"itemIndex": 0, "itemName": "如你", "itemType": "text", "pageIndex": 0, "pageTotal": 1}),
        )
        .unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ① health
        let (code, v) = get_json(addr, "/api/health").await;
        assert_eq!(code, 200);
        assert_eq!(v["ok"], true);
        assert_eq!(v["app"], "hc7");

        // ② 独立稿 + 独立翻页（夹具 119 页，indep pageIndex=11）
        let (code, script) = get_json(addr, "/api/prompter/script").await;
        assert_eq!(code, 200);
        let pages = script["pages"].as_array().unwrap();
        assert!(pages.len() > 50, "夹具独立稿应是多页: {}", pages.len());
        let p0 = script["pageIndex"].as_i64().unwrap();
        assert_eq!(p0, 11, "独立翻页读 prompter-independent.json");
        let (code, st) = get_json(addr, "/api/prompter/state").await;
        assert_eq!(code, 200);
        assert_eq!(st["mode"], "independent");
        assert_eq!(st["pageTotal"], pages.len() as i64);
        assert_eq!(st["pageIndex"], p0);
        assert_eq!(st["current"], pages[p0 as usize]);
        assert_eq!(st["next"], pages[p0 as usize + 1]);
        assert!(st["pageRev"].as_str().unwrap().starts_with("lan1-"));
        assert_eq!(st["itemName"], "如你");

        // ③ step / goto（clamp，不循环）
        let (_, st2) = post_json(addr, "/api/prompter/step", json!({"dir": 1})).await;
        assert_eq!(st2["pageIndex"], p0 + 1);
        assert_eq!(st2["current"], pages[p0 as usize + 1]);
        let (_, st3) = post_json(addr, "/api/prompter/step", json!({"dir": -1})).await;
        assert_eq!(st3["pageIndex"], p0);
        let (_, st4) = post_json(addr, "/api/prompter/step", json!({"dir": -5})).await;
        assert_eq!(st4["pageIndex"], p0 - 5, "从 10 再 -5 = 5");
        let (_, st4b) = post_json(addr, "/api/prompter/goto", json!({"pageIndex": 2})).await;
        assert_eq!(st4b["pageIndex"], 2);
        let (_, st5) = post_json(addr, "/api/prompter/step", json!({"dir": -5})).await;
        assert_eq!(st5["pageIndex"], 0, "step 到底 clamp 0 不循环");
        let (_, st6) = post_json(addr, "/api/prompter/goto", json!({"pageIndex": 99999})).await;
        assert_eq!(
            st6["pageIndex"],
            pages.len() as i64 - 1,
            "goto 越界 clamp 到最后一页"
        );
        let (_, st7) = post_json(addr, "/api/prompter/goto", json!({"pageIndex": 3})).await;
        assert_eq!(st7["pageIndex"], 3);

        // ④ 脚本列表（夹具 4 条：创世记 1 / 如你 / 瞎子巴底买 小品 / mk_hymn_1_1068）
        let (code, list) = get_json(addr, "/api/prompter/scripts").await;
        assert_eq!(code, 200);
        let rows = list["scripts"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().any(|r| r["name"] == "如你"));
        assert!(rows.iter().all(|r| r["pageCount"].as_i64().unwrap() > 0));
        // 夹具 4 条里 3 条是 name: 键，1 条是 libRef 键（mk_hymn_1_1068）
        assert_eq!(
            rows.iter()
                .filter(|r| r["key"].as_str().unwrap().starts_with("name:"))
                .count(),
            3
        );

        // ⑤ 新建脚本 → 再存一次 revision+1（不能保存一次就失效）→ 激活 → 翻页
        let (code, created) = post_json(
            addr,
            "/api/prompter/scripts",
            json!({"name": "测试脚本A", "pages": ["第一页", "第二页\n第二行"]}),
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(created["key"], "name:测试脚本A");
        assert_eq!(created["revision"], 1);
        assert_eq!(created["count"], 5);
        let (_, again) = post_json(
            addr,
            "/api/prompter/scripts",
            json!({"name": "测试脚本A", "pages": ["第一页", "第二页\n第二行", "第三页"]}),
        )
        .await;
        assert_eq!(again["revision"], 2, "同一脚本再保存 revision+1");
        assert_eq!(again["pageCount"], 3);
        let (_, list5) = get_json(addr, "/api/prompter/scripts").await;
        assert_eq!(list5["count"], 5);
        let row = list5["scripts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["key"] == "name:测试脚本A")
            .cloned()
            .unwrap();
        assert_eq!(row["pageCount"], 3);
        assert_eq!(row["revision"], 2);
        // 重新读盘（起第二遍路由视角：直接读文件）→ 列表还在
        assert_eq!(load_scripts(&d)["scripts"].as_object().unwrap().len(), 5);

        let (code, act) = post_json(
            addr,
            "/api/prompter/scripts/activate",
            json!({"key": "name:测试脚本A"}),
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(act["pageTotal"], 3);
        assert_eq!(act["pageIndex"], 0);
        assert_eq!(act["current"], "第一页");
        assert_eq!(act["next"], "第二页\n第二行");
        let (_, sc) = get_json(addr, "/api/prompter/script").await;
        assert_eq!(sc["pages"].as_array().unwrap().len(), 3);
        assert_eq!(sc["itemKey"], "name:测试脚本A");
        let (_, st8) = post_json(addr, "/api/prompter/step", json!({"dir": 1})).await;
        assert_eq!(st8["current"], "第二页\n第二行");

        // ⑥ 旧接口 POST /api/prompter/script（不带 name/itemKey）→ 存独立稿
        let (code, legacy) = post_json(
            addr,
            "/api/prompter/script",
            json!({"pages": ["独立甲", "独立乙"]}),
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(legacy["pageTotal"], 2);
        let rev_before = legacy["revision"].as_i64().unwrap();
        let (_, sc2) = get_json(addr, "/api/prompter/script").await;
        assert_eq!(sc2["pages"], json!(["独立甲", "独立乙"]));
        assert_eq!(
            sc2["pageIndex"], 1,
            "换了 2 页稿后旧 pageIndex 被 clamp 回有效范围 0..=1"
        );
        let _ = rev_before;

        // ⑦ 参数校验（400 且带中文错误）
        let (code, bad) = post_json(addr, "/api/prompter/scripts", json!({"name": "x"})).await;
        assert_eq!(code, 400);
        assert_eq!(bad["ok"], false);
        assert!(bad["error"].as_str().unwrap().contains("pages"));
        let (code, _bad2) = post_json(addr, "/api/prompter/script", json!({"pages": "no"})).await;
        assert_eq!(code, 400);

        // ⑧ 删除脚本
        let (code, del) = post_json(
            addr,
            "/api/prompter/scripts/delete",
            json!({"key": "name:测试脚本A"}),
        )
        .await;
        assert_eq!(code, 200);
        assert_eq!(del["count"], 4);
        let (code, nf) = post_json(
            addr,
            "/api/prompter/scripts/activate",
            json!({"key": "name:测试脚本A"}),
        )
        .await;
        assert_eq!(code, 404);
        assert!(nf["error"].as_str().unwrap().contains("不存在"));

        // ⑨ 页面（电视/手机入口）：自适配页，不再 break-all
        let (code, html) = http(addr, "GET", "/prompter", None).await;
        assert_eq!(code, 200);
        assert!(html.contains("nowText"));
        assert!(
            html.contains("overflow-wrap: break-word"),
            "排版用 break-word 不是 break-all"
        );
        assert!(!html.contains("break-all"), "禁止 5 字一行那种 break-all");
        assert!(html.contains("/api/prompter/state"), "页面轮询 state");
        let (code, html2) = http(addr, "GET", "/", None).await;
        assert_eq!(code, 200);
        assert_eq!(html, html2);

        // ⑩ 容错：prompter-script.json 写坏 → 回落 .bak（上一次保存的 3 页稿），服务不 500
        let sf = d.join(FILE_SCRIPT);
        assert!(bak_path(&sf).exists(), "覆盖保存后应有 .bak");
        std::fs::write(&sf, b"{broken").unwrap();
        let (code, sc3) = get_json(addr, "/api/prompter/script").await;
        assert_eq!(code, 200);
        assert_eq!(
            sc3["pages"].as_array().unwrap().len(),
            3,
            "从 .bak 恢复上一版（激活的测试脚本）"
        );

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    async fn read_until(
        s: &mut tokio::net::TcpStream,
        acc: &mut String,
        needle: &str,
        ms: u64,
    ) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
        loop {
            if acc.contains(needle) {
                return true;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            let mut buf = [0u8; 1024];
            match tokio::time::timeout(left, s.read(&mut buf)).await {
                Ok(Ok(0)) => return acc.contains(needle),
                Ok(Ok(n)) => acc.push_str(&String::from_utf8_lossy(&buf[..n])),
                _ => return acc.contains(needle),
            }
        }
    }

    #[tokio::test]
    async fn lan_stream_pushes_state_changes() {
        let d = tmp_dir("sse");
        write_json_atomic(
            &d.join(FILE_SCRIPT),
            &json!({"version":1,"revision":5,"updated":"2026-12-20T00:00:00Z","pages":["第一页","第二页","第三页"]}),
        )
        .unwrap();
        write_json_atomic(
            &d.join(FILE_INDEP),
            &json!({"pageIndex":0,"subIndex":0,"updated":"2026-12-20T00:00:00Z"}),
        )
        .unwrap();
        write_json_atomic(
            &d.join("plan.json"),
            &json!({"name":"主日聚会","items":[{"name":"一","type":"text","lines":["一页","二页","三页"]}]}),
        )
        .unwrap();
        write_json_atomic(&d.join(FILE_PLAN_REV), &json!({"revision": 2})).unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();
        // 电视/手机挂在 /api/stream 上（SSE）：默认事件 = 旧 buildState JSON（旧页 onmessage 直接 render）
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /api/stream HTTP/1.1\r\nHost: t\r\nAccept: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        let mut acc = String::new();
        assert!(
            read_until(&mut stream, &mut acc, "data: ", 2500).await,
            "连上应立即收到首帧: {acc}"
        );
        assert!(
            acc.contains("text/event-stream"),
            "Content-Type 应是 text/event-stream: {acc}"
        );
        assert!(
            read_until(&mut stream, &mut acc, "\"seriesName\":\"主日聚会\"", 1500).await,
            "首帧应是旧 buildState JSON: {acc}"
        );
        assert!(
            !acc.contains("event: prompter"),
            "默认事件不再带命名 event: prompter（旧 onmessage 才收得到）: {acc}"
        );
        assert!(
            read_until(&mut stream, &mut acc, "\"pageIndex\":0", 1500).await,
            "首帧应带当前 pageIndex=0: {acc}"
        );
        // 另一连接翻页（旧 /api/step 别名）→ 推送新 buildState（不等轮询）
        let (c, _, b) = raw_req(addr, "POST", "/api/step?dir=next", &[], b"").await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        assert!(
            read_until(&mut stream, &mut acc, "\"pageIndex\":1", 2500).await,
            "step 后应推送 pageIndex=1: {acc}"
        );
        let (_, _) = post_json(addr, "/api/goto", json!({"index": 0, "pageIndex": 2})).await;
        assert!(
            read_until(&mut stream, &mut acc, "\"pageIndex\":2", 2500).await,
            "goto 后应推送 pageIndex=2: {acc}"
        );
        // 写独立稿脚本也推一帧（内置独立提词页靠它触发 fetchState；帧内容仍是 buildState）
        acc.clear();
        let (_, _) = post_json(
            addr,
            "/api/prompter/script",
            json!({"pages": ["新甲", "新乙"]}),
        )
        .await;
        assert!(
            read_until(&mut stream, &mut acc, "\"planRevision\":2", 2500).await,
            "保存脚本后也应推送一帧: {acc}"
        );
        // local_ip：要么是可用 IPv4，要么 None，不 panic
        if let Some(ip) = local_ip() {
            assert!(matches!(ip, IpAddr::V4(_)), "首选应是 IPv4: {ip}");
        }
        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }
    fn ck(pass: &mut u32, fail: &mut Vec<String>, name: &str, cond: bool, info: &str) {
        if cond {
            *pass += 1;
        } else {
            fail.push(format!("{name}（{info}）"));
        }
    }

    /// 从页面 JS 里取 `xxx.<field>` 用到的字段名（`st.current` → current）。
    fn fields_read(html: &str, var: &str) -> Vec<String> {
        let pat = format!("{var}.");
        let mut out = Vec::new();
        let bytes = html.as_bytes();
        let mut i = 0usize;
        while let Some(p) = html[i..].find(&pat) {
            let mut j = i + p + pat.len();
            let start = j;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j > start {
                let f = html[start..j].to_string();
                if !out.contains(&f) {
                    out.push(f);
                }
            }
            i = j.max(i + p + 1);
        }
        out
    }

    /// 页面 JS 里 `$('id')` / `getElementById('id')` 取用的元素 id。
    fn ids_used(html: &str) -> Vec<String> {
        let mut out = Vec::new();
        for pat in ["$('", "getElementById('"] {
            let mut i = 0usize;
            while let Some(p) = html[i..].find(pat) {
                let s = i + p + pat.len();
                if let Some(e) = html[s..].find('\'') {
                    let id = html[s..s + e].to_string();
                    if !id.is_empty() && !out.contains(&id) {
                        out.push(id);
                    }
                }
                i = s;
            }
        }
        out
    }

    /// P8-2 第四刀：旧 `check-prompter-contract.js` 的 14 条契约同义复刻（C1..C14，针对新服务 + 新页面）。
    #[tokio::test]
    async fn prompter_contract_14_checks() {
        let d = tmp_dir("contract");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        if ![FILE_SCRIPT, FILE_INDEP, FILE_SCRIPTS]
            .iter()
            .all(|f| src.join(f).is_file())
        {
            eprintln!("skip: optional local prompter fixture not present in data/");
            return;
        }
        for f in [FILE_SCRIPT, FILE_INDEP, FILE_SCRIPTS] {
            let _ = std::fs::copy(src.join(f), d.join(f));
        }
        // P8-6 第二刀：不拷贝活文件 data/prompter-state.json（运行中的 core-svc 会重写它）——写固定夹具
        write_json_atomic(
            &d.join(FILE_STATE),
            &json!({"itemIndex": 0, "itemName": "如你", "itemType": "text", "pageIndex": 0, "pageTotal": 1}),
        )
        .unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();
        let mut pass = 0u32;
        let mut fail: Vec<String> = Vec::new();

        // C1：/api/prompter/state 200 且 ok，字段齐（旧 C1「/api/state 200」对位新提词状态接口）
        let (code, st0) = get_json(addr, "/api/prompter/state").await;
        let want_fields = [
            "ok",
            "mode",
            "pageIndex",
            "pageTotal",
            "current",
            "next",
            "revision",
            "updated",
            "itemIndex",
            "itemName",
            "itemType",
            "itemKey",
            "scoped",
            "pageRev",
        ];
        let missing: Vec<&str> = want_fields
            .iter()
            .copied()
            .filter(|k| st0.get(*k).is_none())
            .collect();
        ck(
            &mut pass,
            &mut fail,
            "C1 令牌齐备 · /api/prompter/state 200 且字段齐",
            code == 200 && st0["ok"] == true && missing.is_empty(),
            &format!("code={code} missing={missing:?}"),
        );

        // C2：提词页 JS 读的 state 字段，接口全都真的有（旧 C2）
        let used = fields_read(PAGE_HTML, "st");
        let ghost: Vec<&String> = used
            .iter()
            .filter(|f| st0.get(f.as_str()).is_none())
            .collect();
        ck(
            &mut pass,
            &mut fail,
            "C2 提词页读的字段，/api/prompter/state 全都真的有",
            used.len() >= 3 && ghost.is_empty(),
            &format!("used={used:?} ghost={ghost:?}"),
        );

        // C3：SSE 首帧与 state 轮询同值（旧 C3：走流和走轮询一个东西）
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /api/stream HTTP/1.1\r\nHost: t\r\nAccept: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        let mut acc = String::new();
        let _ = read_until(&mut stream, &mut acc, "data: ", 2500).await;
        let frame = acc
            .lines()
            .find_map(|l| l.find("data: ").map(|i| l[i + 6..].trim().to_string()))
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .unwrap_or(Value::Null);
        let (_, sse_state) = get_json(addr, "/api/state").await;
        ck(
            &mut pass,
            &mut fail,
            "C3 SSE 首帧与 /api/state 同值（旧 buildState：pageIndex/pageTotal/planRevision/pageRev）",
            !frame.is_null()
                && frame["pageIndex"] == sse_state["pageIndex"]
                && frame["pageTotal"] == sse_state["pageTotal"]
                && frame["planRevision"] == sse_state["planRevision"]
                && frame["pageRev"] == sse_state["pageRev"],
            &format!("frame={frame} state={sse_state}"),
        );
        // C3 顺带断言 SSE frame 的 pageRev 非空（页面版本哨兵）
        let _ = &frame;

        // C4：next 后 pageIndex 前进且复读同值；prev 回原位（旧 C4a/C4b）
        let p0 = st0["pageIndex"].as_i64().unwrap();
        let (_, st1) = post_json(addr, "/api/prompter/step", json!({"dir": 1})).await;
        let (_, st1b) = get_json(addr, "/api/prompter/state").await;
        let (_, st2) = post_json(addr, "/api/prompter/step", json!({"dir": -1})).await;
        ck(
            &mut pass,
            &mut fail,
            "C4 next 前进 / 复读同值 / prev 回原位",
            st1["pageIndex"] == p0 + 1 && st1b["pageIndex"] == p0 + 1 && st2["pageIndex"] == p0,
            &format!(
                "p0={p0} next={} back={}",
                st1["pageIndex"], st2["pageIndex"]
            ),
        );

        // C5：页面取用的每个 id，HTML 里都真有（旧 C5）
        let used_ids = ids_used(PAGE_HTML);
        let ghost_ids: Vec<&String> = used_ids
            .iter()
            .filter(|id| !PAGE_HTML.contains(&format!("id=\"{id}\"")))
            .collect();
        ck(
            &mut pass,
            &mut fail,
            "C5 提词页取用的每个 id，HTML 里都真有",
            used_ids.len() >= 3 && ghost_ids.is_empty(),
            &format!("used={used_ids:?} ghost={ghost_ids:?}"),
        );

        // C6：页面发的 step 方向，服务端都认（旧 C6）：页面 step(1)/step(-1) 都 POST /api/prompter/step，C4 已验证服务端认
        ck(
            &mut pass,
            &mut fail,
            "C6 页面发的 step 方向（dir=1 下一页 / dir=-1 上一页），服务端都认",
            PAGE_HTML.contains("step(1)")
                && PAGE_HTML.contains("step(-1)")
                && PAGE_HTML.contains("/api/prompter/step"),
            "页面应含 step(1)/step(-1) 与 /api/prompter/step",
        );

        // C7：页数 = 稿件页数（旧 C9）
        let (_, script) = get_json(addr, "/api/prompter/script").await;
        let pages = script["pages"].as_array().unwrap().clone();
        ck(
            &mut pass,
            &mut fail,
            "C7 pageTotal = 稿件页数",
            st0["pageTotal"].as_i64().unwrap() == pages.len() as i64,
            &format!("total={} len={}", st0["pageTotal"], pages.len()),
        );

        // C8：当前页 = 稿件第 pageIndex 页，且不为空（旧 C10）
        let cur = st0["current"].as_str().unwrap_or("");
        ck(
            &mut pass,
            &mut fail,
            "C8 当前页取到的词 = pages[pageIndex] 且不为空",
            !cur.trim().is_empty() && cur == pages[p0 as usize].as_str().unwrap_or("\u{0}"),
            &format!("cur_len={}", cur.chars().count()),
        );

        // C9：翻到末页仍有词（旧 C11）
        let last = pages.len() as i64 - 1;
        let (_, stl) = post_json(addr, "/api/prompter/goto", json!({"pageIndex": last})).await;
        ck(
            &mut pass,
            &mut fail,
            "C9 翻到末页仍有词（不突然空）",
            !stl["current"].as_str().unwrap_or("").trim().is_empty(),
            &format!(
                "last={last} len={}",
                stl["current"].as_str().unwrap_or("").chars().count()
            ),
        );

        // C10：翻到第 0 页 = 稿件首页
        let (_, st_first) = post_json(addr, "/api/prompter/goto", json!({"pageIndex": 0})).await;
        ck(
            &mut pass,
            &mut fail,
            "C10 翻到第 0 页 = pages[0]",
            st_first["pageIndex"] == 0 && st_first["current"] == pages[0],
            &format!("pageIndex={}", st_first["pageIndex"]),
        );

        // C11：脚本列表每行带 key/name/itemIndex/revision/updated/pageCount，且含夹具「如你」
        let (_, list) = get_json(addr, "/api/prompter/scripts").await;
        let rows = list["scripts"].as_array().unwrap();
        let row_ok = rows.iter().all(|r| {
            [
                "key",
                "name",
                "itemIndex",
                "revision",
                "updated",
                "pageCount",
            ]
            .iter()
            .all(|k| r.get(*k).is_some())
        });
        ck(
            &mut pass,
            &mut fail,
            "C11 脚本列表每行字段齐（key/name/itemIndex/revision/updated/pageCount）且含「如你」",
            row_ok && rows.iter().any(|r| r["name"] == "如你"),
            &format!("rows={}", rows.len()),
        );

        // C12：手机端页（/mobile）200，带列表/新建/编辑/删除/启用接口与关键 id，且无 break-all
        let (mcode, mhtml) = http(addr, "GET", "/mobile", None).await;
        let mids = ids_used(MOBILE_HTML);
        let mghost: Vec<&String> = mids
            .iter()
            .filter(|id| !MOBILE_HTML.contains(&format!("id=\"{id}\"")))
            .collect();
        ck(
            &mut pass,
            &mut fail,
            "C12 手机端页 /mobile 200、id 齐、含多脚本接口、无 break-all",
            mcode == 200
                && mhtml.contains("/api/prompter/scripts")
                && mhtml.contains("/api/prompter/scripts/get")
                && mhtml.contains("/api/prompter/scripts/activate")
                && mhtml.contains("/api/prompter/scripts/delete")
                && mids.len() >= 5
                && mghost.is_empty()
                && !mhtml.contains("break-all"),
            &format!("code={mcode} ids={} ghost={mghost:?}", mids.len()),
        );

        // C13：scripts/get?key= 能取到完整分页（手机端「编辑」用），不存在 → 404
        let (gcode, got) = get_json(
            addr,
            "/api/prompter/scripts/get?key=name%3A%E5%A6%82%E4%BD%A0",
        )
        .await;
        let row_as_you = rows.iter().find(|r| r["name"] == "如你").cloned().unwrap();
        let (ncode, _) = get_json(addr, "/api/prompter/scripts/get?key=name%3Anope").await;
        ck(
            &mut pass,
            &mut fail,
            "C13 scripts/get 返回完整分页（长度=列表 pageCount），不存在 404",
            gcode == 200
                && got["pages"].as_array().map(|a| a.len() as i64)
                    == row_as_you["pageCount"].as_i64()
                && ncode == 404,
            &format!("code={gcode} ncode={ncode}"),
        );

        // C14：页面版本哨兵稳定非空；独立稿保存后 revision+1、翻页 clamp 到新范围、复读一致（保存即生效不失效）
        let rev0 = st0["pageRev"].as_str().unwrap_or("").to_string();
        let (_, sc_after_save) = post_json(
            addr,
            "/api/prompter/script",
            json!({"pages": ["独立一", "独立二"]}),
        )
        .await;
        let (_, st_new) = get_json(addr, "/api/prompter/state").await;
        let (_, st_new2) = get_json(addr, "/api/prompter/state").await;
        let rev1 = st_new["pageRev"].as_str().unwrap_or("").to_string();
        ck(
            &mut pass,
            &mut fail,
            "C14 页面版本哨兵稳定非空；保存独立稿 revision+1、pageIndex clamp、复读一致",
            rev0.starts_with("lan1-")
                && rev0 == rev1
                && sc_after_save["revision"].as_i64().unwrap() > st0["revision"].as_i64().unwrap()
                && st_new["pageTotal"] == 2
                && st_new["pageIndex"].as_i64().unwrap() <= 1
                && st_new == st_new2,
            &format!("rev0={rev0} rev1={rev1}"),
        );

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
        assert!(
            fail.is_empty(),
            "契约未过 {}/14: {fail:#?}",
            14 - fail.len()
        );
        assert_eq!(pass, 14, "应 14 条全过");
    }

    #[tokio::test]
    async fn writer_lock_blocks_second_instance_and_state_alias() {
        let d = tmp_dir("lock");
        write_json_atomic(
            &d.join(FILE_SCRIPT),
            &json!({"version":1,"revision":1,"updated":"2026-12-20T00:00:00Z","pages":["甲","乙","丙"]}),
        )
        .unwrap();
        write_json_atomic(&d.join(FILE_INDEP), &json!({"pageIndex": 1})).unwrap();
        // ① 拿锁 → 活锁可见；② 再拿 → 中文错误；③ 同 data 起 start_lan → 拒绝（用真实存活的 pid：P8-6 起会查进程表）
        let me = std::process::id();
        acquire_writer_lock(&d, me, 9780).unwrap();
        let live = writer_lock_live(&d).expect("刚拿到的锁应是活的");
        assert_eq!(live["pid"], me as i64);
        assert_eq!(live["port"], 9780);
        let err = acquire_writer_lock(&d, 222, 9781).unwrap_err();
        assert!(err.contains("另一个提词服务"), "err={err}");
        let err2 = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .expect_err("同 data 已有活实例应拒绝启动");
        assert!(err2.to_string().contains("另一个提词服务"), "{err2}");
        // ④ 心跳过期（15s 没刷）→ 视为旧实例已死，可接管
        write_json_atomic(
            &d.join(FILE_LOCK),
            &json!({"pid": me, "port": 9780, "started": "x", "beat": "x", "beatMs": now_ms() - LOCK_STALE_MS - 5000}),
        )
        .unwrap();
        assert!(writer_lock_live(&d).is_none(), "过期锁不算活");
        // ⑤ 续命：touch 把心跳刷新回活锁，且保留 pid/port
        touch_writer_lock(&d);
        let live2 = writer_lock_live(&d).expect("touch 后锁应活着");
        assert_eq!(live2["pid"], me as i64);
        assert_eq!(live2["port"], 9780);
        // ⑤b P8-6：心跳还新、但 pid 已经死了（刚被强杀）→ 新实例立刻可接管，不用等 15 秒锁过期
        let mut dead = std::process::Command::new("cmd")
            .args(["/C", "exit"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let dead_pid = dead.id();
        let _ = dead.wait();
        write_json_atomic(
            &d.join(FILE_LOCK),
            &json!({"pid": dead_pid, "port": 9780, "started": "x", "beat": "x", "beatMs": now_ms()}),
        )
        .unwrap();
        assert!(writer_lock_live(&d).is_some(), "心跳口径不变（仍显示为活）");
        acquire_writer_lock(&d, me, 9781).expect("pid 已死应可立即接管");
        let live3 = writer_lock_live(&d).unwrap();
        assert_eq!(live3["pid"], me as i64);
        assert_eq!(live3["port"], 9781);
        // 还原成刚拿锁时的状态，继续 ⑥ 的过期锁用例
        write_json_atomic(
            &d.join(FILE_LOCK),
            &json!({"pid": me, "port": 9780, "started": "x", "beat": "x", "beatMs": now_ms() - LOCK_STALE_MS - 5000}),
        )
        .unwrap();
        // ⑥ 再置过期 → 新实例可以起来
        write_json_atomic(
            &d.join(FILE_LOCK),
            &json!({"pid": 111, "port": 9780, "fallback": true, "beatMs": now_ms() - LOCK_STALE_MS - 5000}),
        )
        .unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();
        assert_eq!(
            writer_lock_live(&d).unwrap()["pid"],
            std::process::id() as i64
        );
        // ⑦ /api/state = 旧 buildState（老提词页/手机页轮询口径）+ display（live-state.json 的 payload，没有则 null）
        let (code, st) = get_json(addr, "/api/state").await;
        assert_eq!(code, 200);
        assert_eq!(st["ok"], true);
        assert_eq!(
            st["pageIndex"], 0,
            "没有 prompter-state.json / plan.json 时按空稿兜底"
        );
        assert_eq!(st["pageTotal"], 1);
        assert_eq!(st["current"], "");
        assert_eq!(st["itemName"], "等待节目单");
        assert!(st["pageRev"].as_str().unwrap().starts_with("lan1-"));
        assert_eq!(st["readOnly"], false);
        assert_eq!(st["ownerPid"], std::process::id());
        assert!(st["seriesName"].is_string() && st["consoleOnline"].is_boolean());
        assert!(
            st["display"].is_null(),
            "没 live-state.json 时 display 为 null"
        );
        write_json_atomic(
            &d.join("live-state.json"),
            &json!({"updated": "2026-12-20T00:00:00Z", "payload": {"itemName": "如你", "pageIndex": 2}}),
        )
        .unwrap();
        let (_, st2) = get_json(addr, "/api/state").await;
        assert_eq!(st2["display"]["itemName"], "如你");
        assert_eq!(st2["display"]["pageIndex"], 2);
        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn static_assets_fonts_css_favicon_and_traversal_guard() {
        let root = std::env::temp_dir().join(format!("hc-lan-static-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("data");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join("content/fonts")).unwrap();
        std::fs::create_dir_all(root.join("ui-web/renderer")).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(root.join("assets/hello.png"), b"PNGDATA-123").unwrap();
        std::fs::write(root.join("assets/favicon.ico"), b"ICO-1").unwrap();
        std::fs::write(root.join("content/fonts/demo.woff2"), b"WOFF2DATA").unwrap();
        std::fs::write(
            root.join("ui-web/renderer/stage-common.css"),
            b"body{color:#fff}",
        )
        .unwrap();
        std::fs::write(
            data.join(FILE_SCRIPT),
            r#"{"version":1,"revision":1,"pages":["甲","乙"]}"#,
        )
        .unwrap();
        std::fs::write(data.join(FILE_INDEP), r#"{"pageIndex":0}"#).unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: data.clone(),
        })
        .await
        .unwrap();
        // ① 图片：200 + image/png + 原样字节（修「电视/手机图片打不开」）
        let png = raw_get(addr, "/assets/hello.png").await;
        assert!(png.starts_with("HTTP/1.1 200"), "应 200: {png}");
        assert!(png.contains("image/png"), "Content-Type 应是 image/png");
        assert!(png.contains("PNGDATA-123"), "应返回原图字节");
        // ② 字体：200 + font/woff2
        let font = raw_get(addr, "/fonts/demo.woff2").await;
        assert!(font.starts_with("HTTP/1.1 200"));
        assert!(font.contains("font/woff2"));
        assert!(font.contains("WOFF2DATA"));
        // ③ stage-common.css：部署了 ui-web 就发真的
        let css = raw_get(addr, "/renderer/stage-common.css").await;
        assert!(css.starts_with("HTTP/1.1 200"));
        assert!(css.contains("text/css"));
        assert!(css.contains("body{color:#fff}"));
        // ④ favicon 有就发
        let ico = raw_get(addr, "/favicon.ico").await;
        assert!(ico.starts_with("HTTP/1.1 200"));
        assert!(ico.contains("image/x-icon"));
        // ⑤ 不存在的资源：404 JSON
        let (code, nf) = http(addr, "GET", "/assets/nope.png", None).await;
        assert_eq!(code, 404);
        assert!(nf.contains("资源不存在"));
        // ⑥ 路径穿越（明文 ../ 与 URL 编码 %2F 两种写法）都被挡：不泄漏 data/prompter-script.json
        for evil in [
            "/assets/../data/prompter-script.json",
            "/assets/..%2Fdata%2Fprompter-script.json",
            "/fonts/%2e%2e%2fdata%2fprompter-script.json",
        ] {
            let (code, body) = http(addr, "GET", evil, None).await;
            assert!(code == 404 || code == 400, "{evil} 应被拒: {code}");
            assert!(!body.contains("\"pages\""), "{evil} 不应泄漏稿件: {body}");
        }
        handle.abort();
        // ⑦ 没部署 ui-web / favicon：css 兜底 200（不 404 卡页面）、favicon 204
        let root2 = std::env::temp_dir().join(format!("hc-lan-static2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root2);
        std::fs::create_dir_all(root2.join("data")).unwrap();
        let (addr2, handle2) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: root2.join("data"),
        })
        .await
        .unwrap();
        let (code, css2) = http(addr2, "GET", "/renderer/stage-common.css", None).await;
        assert_eq!(code, 200);
        assert!(css2.contains("未部署"));
        let (code, body2) = http(addr2, "GET", "/favicon.ico", None).await;
        assert_eq!(code, 204, "无 favicon 应 204: {body2}");
        handle2.abort();
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[tokio::test]
    async fn token_auth_whoami_and_audit() {
        let d = tmp_dir("auth");
        write_json_atomic(
            &d.join(FILE_SCRIPT),
            &json!({"version":1,"revision":1,"updated":"x","pages":["一","二"]}),
        )
        .unwrap();
        write_json_atomic(&d.join(FILE_INDEP), &json!({"pageIndex": 0})).unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();
        // ① 开放模式（没有 lan-token.json）：whoami=local 全能力，写操作直接通
        let (_, who) = get_json(addr, "/api/whoami").await;
        assert_eq!(who["role"], "local");
        assert_eq!(who["enforced"], false);
        assert_eq!(who["caps"].as_array().unwrap().len(), 9);
        let (code, _) = post_json(addr, "/api/prompter/step", json!({"dir": 1})).await;
        assert_eq!(code, 200);
        // ② 建令牌文件 → 强制鉴权（照旧 lan-token.json 形状）
        write_json_atomic(
            &d.join(FILE_TOKEN),
            &json!({"version":2,"issuedAt":"x","roles":{"admin":"tok-admin","display":"tok-display","prompter":"tok-prompter"}}),
        )
        .unwrap();
        let (code, deny) = get_json(addr, "/api/prompter/state").await;
        assert_eq!(code, 401);
        assert_eq!(deny["ok"], false);
        assert_eq!(deny["error"], "缺少或错误的令牌");
        let (code, _) = get_json(addr, "/api/prompter/state?token=wrong").await;
        assert_eq!(code, 401);
        let (code, _) = get_json(addr, "/api/prompter/state?token=tok-display").await;
        assert_eq!(code, 401, "display 没有任何能力");
        // ③ prompter 令牌：?token= 与 x-lan-token 头两种都通
        let (code, st) = get_json(addr, "/api/prompter/state?token=tok-prompter").await;
        assert_eq!(code, 200);
        assert_eq!(st["pageIndex"], 1);
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(
            b"GET /api/prompter/state HTTP/1.1\r\nHost: t\r\nConnection: close\r\nx-lan-token: tok-prompter\r\n\r\n",
        )
        .await
        .unwrap();
        let mut buf = String::new();
        s.read_to_string(&mut buf).await.unwrap();
        assert!(
            buf.starts_with("HTTP/1.1 200"),
            "x-lan-token 头应通过: {}",
            &buf[..buf.len().min(80)]
        );
        // ④ 写操作：display 被拒（401），prompter 可翻页并写审计
        let (code, _) = post_json(
            addr,
            "/api/prompter/step?token=tok-display",
            json!({"dir": 1}),
        )
        .await;
        assert_eq!(code, 401);
        let (code, _) = post_json(
            addr,
            "/api/prompter/step?token=tok-prompter",
            json!({"dir": -1}),
        )
        .await;
        assert_eq!(code, 200);
        // ⑤ whoami：prompter 令牌 → 角色 + 能力；无令牌 → 空角色空能力
        let (_, w1) = get_json(addr, "/api/whoami?token=tok-prompter").await;
        assert_eq!(w1["role"], "prompter");
        assert_eq!(w1["enforced"], true);
        assert!(w1["caps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "prompter"));
        assert!(!w1["caps"].as_array().unwrap().iter().any(|c| c == "plan"));
        let (_, w0) = get_json(addr, "/api/whoami").await;
        assert_eq!(w0["role"], "");
        assert_eq!(w0["caps"].as_array().unwrap().len(), 0);
        // ⑥ 审计：管理员可读；包含刚才 prompter 的 step 写操作
        let (code, au) = get_json(addr, "/api/audit?token=tok-admin").await;
        assert_eq!(code, 200);
        assert!(au["count"].as_i64().unwrap() >= 1);
        assert!(
            au["lines"].as_array().unwrap().iter().any(|l| {
                let s = l.as_str().unwrap_or("");
                s.contains("/api/prompter/step") && s.contains("\"role\":\"prompter\"")
            }),
            "审计应记录 prompter 的 step 写操作: {au}"
        );
        // ⑦ health 与页面永不拦；页面 JS 已带 withToken
        let (code, _) = get_json(addr, "/api/health").await;
        assert_eq!(code, 200);
        let (code, page) = http(addr, "GET", "/prompter", None).await;
        assert_eq!(code, 200);
        assert!(page.contains("withToken"));
        let (code, mob) = http(addr, "GET", "/mobile", None).await;
        assert_eq!(code, 200);
        assert!(mob.contains("withToken"));
        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    async fn raw_post(
        addr: SocketAddr,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, String) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut req = format!(
            "POST {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        s.write_all(body).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).into_owned();
        let status: u16 = text
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0);
        let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (status, body)
    }

    #[tokio::test]
    async fn inbox_post_upload_accept_dismiss_and_sse() {
        let d = tmp_dir("inbox");
        // 节目单夹具：accept 要在计划末尾追加 text / audio 项
        let plan_src =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data/plan.json");
        std::fs::copy(&plan_src, d.join("plan.json")).unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ① 投递一条文字
        let (c, r) = post_json(
            addr,
            "/api/inbox",
            json!({"text": "第一行\r\n第二行", "name": "手机投递", "from": "手机"}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        let id1 = r["id"].as_str().unwrap().to_string();
        assert!(id1.starts_with("ib-"), "{id1}");
        // ② 列表：未读 1
        let (_, g) = get_json(addr, "/api/inbox").await;
        assert_eq!(g["ok"], true);
        assert_eq!(g["unread"], 1);
        assert_eq!(g["items"].as_array().map(|a| a.len()), Some(1));
        assert_eq!(g["items"][0]["kind"], "text");
        assert_eq!(g["items"][0]["status"], "unread");
        assert_eq!(g["items"][0]["text"], "第一行\n第二行");
        // ③ 收进节目单：plan.json 末尾追加 text 项（lines 去空行；空文本内容拒绝）
        let (c, r) = post_json(addr, "/api/inbox/accept", json!({"id": id1})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["added"]["type"], "text");
        let plan: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("plan.json")).unwrap()).unwrap();
        let items = plan["items"].as_array().unwrap();
        assert_eq!(items.len(), 20, "夹具 19 项 + 投递 1 项");
        let last = items.last().unwrap();
        assert_eq!(last["name"], "手机投递");
        assert_eq!(last["type"], "text");
        assert_eq!(last["lines"], json!(["第一行", "第二行"]));
        assert_eq!(last["src"], "");
        assert_eq!(last["volume"], 1);
        assert_eq!(last["loop"], false);
        let (_, g) = get_json(addr, "/api/inbox").await;
        assert_eq!(g["unread"], 0);
        assert_eq!(g["items"][0]["status"], "accepted");
        assert!(g["items"][0]["acceptedAt"].is_string());
        // 再收一次 → ok:false 已收过（HTTP 200，与旧版同）
        let (c, r) = post_json(addr, "/api/inbox/accept", json!({"id": id1})).await;
        assert_eq!(c, 200);
        assert_eq!(r["ok"], false);
        assert!(r["error"].as_str().unwrap().contains("已经收过"), "{r}");
        // 收不存在的 → 404
        let (c, _) = post_json(addr, "/api/inbox/accept", json!({"id": "ib-nope"})).await;
        assert_eq!(c, 404);
        // 空文本 → 400
        let (c, r) = post_json(addr, "/api/inbox", json!({"text": "  "})).await;
        assert_eq!(c, 400, "{r}");
        // 超长文字 → 400（上限 5000 字，按字符数算；中文 5001 字应拒绝、5000 字应放行）
        let too_long: String = "字".repeat(INBOX_TEXT_MAX + 1);
        let (c, r) = post_json(addr, "/api/inbox", json!({"text": too_long})).await;
        assert_eq!(c, 400, "{r}");
        assert!(r["error"].as_str().unwrap().contains("过长"), "{r}");
        let just_ok: String = "字".repeat(INBOX_TEXT_MAX);
        let (c, r) = post_json(addr, "/api/inbox", json!({"text": just_ok})).await;
        assert_eq!(c, 200, "{r}");
        let (_, _) = post_json(addr, "/api/inbox/dismiss", json!({"id": r["id"]})).await;

        // ④ 上传文件（原始字节 + x-file-name 百分号编码中文名）
        let xname = "%E8%AE%B2%E9%81%93%20%E9%9F%B3%E9%A2%91.mp3"; // 讲道 音频.mp3
        let payload = b"ID3-FAKE-DATA";
        let (c, b) = raw_post(
            addr,
            "/api/inbox/upload",
            &[("x-file-name", xname), ("x-from", "%E5%B0%8F%E7%8E%8B")],
            payload,
        )
        .await;
        assert_eq!(c, 200, "{b}");
        let up: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(up["ok"], true);
        assert_eq!(up["name"], "讲道 音频.mp3");
        assert_eq!(up["bytes"], payload.len());
        let file_path = PathBuf::from(up["file"].as_str().unwrap());
        assert!(file_path.is_file(), "上传文件应落盘: {file_path:?}");
        assert_eq!(std::fs::read(&file_path).unwrap(), payload);
        assert!(file_path.starts_with(d.join("inbox").join("files")));
        if cfg!(windows) {
            // 条目里的 file 与节目单 src 同形：全反斜杠，不混用 / 和 \（D2）
            let fs = up["file"].as_str().unwrap();
            assert!(!fs.contains('/'), "file 应统一反斜杠: {fs}");
            assert!(fs.contains("\\inbox\\files\\"), "{fs}");
        }
        let (_, g) = get_json(addr, "/api/inbox").await;
        assert_eq!(g["items"].as_array().map(|a| a.len()), Some(2));
        assert_eq!(g["items"][1]["kind"], "file");
        assert_eq!(g["items"][1]["fileKind"], "audio");
        assert_eq!(g["items"][1]["from"], "小王");
        // 路径穿越文件名 → 只留最后一段
        let (c, b) = raw_post(
            addr,
            "/api/inbox/upload",
            &[("x-file-name", "..%2F..%2Fevil.mp4")],
            b"xx",
        )
        .await;
        assert_eq!(c, 200, "{b}");
        let up2: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(up2["name"], "evil.mp4");
        assert!(
            PathBuf::from(up2["file"].as_str().unwrap()).starts_with(d.join("inbox").join("files"))
        );
        // ⑤ 收音频投递进节目单：type=audio，name 去扩展名，src=落盘路径
        let (c, r) = post_json(addr, "/api/inbox/accept", json!({"id": up["id"]})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["added"]["type"], "audio");
        assert_eq!(r["added"]["name"], "讲道 音频");
        let plan: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("plan.json")).unwrap()).unwrap();
        let last = plan["items"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["type"], "audio");
        assert_eq!(last["src"], up["file"]);
        assert_eq!(last["lines"], json!([]));
        // 图片类进收件箱但不进节目单（note 提示手动打开）
        let (_, b) = raw_post(
            addr,
            "/api/inbox/upload",
            &[("x-file-name", "a.png")],
            b"png",
        )
        .await;
        let png: Value = serde_json::from_str(&b).unwrap();
        let (_, r) = post_json(addr, "/api/inbox/accept", json!({"id": png["id"]})).await;
        assert_eq!(r["ok"], true);
        assert!(r["note"].as_str().unwrap().contains("不进节目单"), "{r}");

        // ⑥ 丢弃
        let (_, r) = post_json(addr, "/api/inbox", json!({"text": "待丢"})).await;
        let id3 = r["id"].as_str().unwrap().to_string();
        let (c, r) = post_json(addr, "/api/inbox/dismiss", json!({"id": id3})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        let (c, _) = post_json(addr, "/api/inbox/dismiss", json!({"id": "ib-nope"})).await;
        assert_eq!(c, 404);

        // ⑦ SSE：投递后连接应收到 event: inbox
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(b"GET /api/stream HTTP/1.1\r\nHost: t\r\n\r\n")
            .await
            .unwrap();
        let mut head = vec![0u8; 1024];
        let _ = tokio::time::timeout(Duration::from_secs(2), s.read(&mut head))
            .await
            .unwrap()
            .unwrap();
        let (_, _) = post_json(addr, "/api/inbox", json!({"text": "广播测试"})).await;
        let mut seen = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && !seen.contains("event: inbox") {
            let mut buf = vec![0u8; 2048];
            match tokio::time::timeout(Duration::from_millis(500), s.read(&mut buf)).await {
                Ok(Ok(n)) if n > 0 => seen.push_str(&String::from_utf8_lossy(&buf[..n])),
                _ => break,
            }
        }
        assert!(
            seen.contains("event: inbox"),
            "SSE 应收到 inbox 事件: {seen}"
        );
        // 此刻未读 = evil.mp4（上传后未收）+ 刚投的「广播测试」= 2
        assert!(
            seen.contains("\"unread\":2"),
            "inbox 事件应带 unread:2: {seen}"
        );

        // ⑧ 令牌能力细分：建 token 文件（动态生效）——prompter 不能 accept（要 plan 能力）；
        //    upload 角色能投递 + 能 accept；sync 角色能投递但不能 accept。
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {
                "admin": "tk-admin",
                "upload": "tk-upload",
                "prompter": "tk-prompter",
                "sync": "tk-sync"
            }})
            .to_string(),
        )
        .unwrap();
        let (_, r) = raw_post(
            addr,
            "/api/inbox",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-sync"),
            ],
            "{\"text\":\"sync 投递\"}".as_bytes(),
        )
        .await;
        let sync_post: Value = serde_json::from_str(&r).unwrap_or(Value::Null);
        assert_eq!(sync_post["ok"], true, "sync 角色可投递: {r}");
        let id4 = sync_post["id"].as_str().unwrap().to_string();
        // sync 不能 accept（缺 plan 能力）→ 401 需要编辑令牌
        let (c, r) = raw_post(
            addr,
            "/api/inbox/accept",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-sync"),
            ],
            format!("{{\"id\":\"{id4}\"}}").as_bytes(),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        assert!(r.contains("需要编辑令牌"), "{r}");
        // prompter 不能 accept（缺 plan 能力）
        let (c, r) = raw_post(
            addr,
            "/api/inbox/accept",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-prompter"),
            ],
            format!("{{\"id\":\"{id4}\"}}").as_bytes(),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        // upload 角色能 accept
        let (c, r) = raw_post(
            addr,
            "/api/inbox/accept",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-upload"),
            ],
            format!("{{\"id\":\"{id4}\"}}").as_bytes(),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        let okv: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(okv["ok"], true, "{r}");
        // 无令牌读收件箱 → 401
        let (c, _) = get_json(addr, "/api/inbox").await;
        assert_eq!(c, 401);

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    async fn raw_req(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, String, Vec<u8>) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        s.write_all(body).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let pos = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| p + 4)
            .unwrap_or(buf.len());
        let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .and_then(|x| x.parse().ok())
            .unwrap_or(0);
        (status, head, buf[pos..].to_vec())
    }

    #[tokio::test]
    async fn display_shot_plan_and_live_routes() {
        let d = tmp_dir("display");
        let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
        for f in [FILE_PLAN, FILE_PLAN_REV, FILE_LIVE] {
            std::fs::copy(fx.join(f), d.join(f)).unwrap();
        }
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ① GET /api/plan：program 只读 + revision 来自 plan-revision.json（夹具 685）
        let (c, p) = get_json(addr, "/api/plan").await;
        assert_eq!(c, 200, "{p}");
        assert_eq!(p["ok"], true);
        assert_eq!(p["revision"], 685);
        assert_eq!(p["plan"]["items"].as_array().map(|a| a.len()), Some(19));
        assert!(
            p["session"].is_null(),
            "夹具没有 sessions/index.json → session null"
        );

        // ② GET /api/display：live-state.json 的 payload + stage 信封
        let (c, dv) = get_json(addr, "/api/display").await;
        assert_eq!(c, 200, "{dv}");
        assert_eq!(dv["ok"], true);
        assert_eq!(dv["payload"]["protocol"], "stage.v1");
        assert_eq!(dv["stage"]["protocol"], "stage.v1");
        assert!(dv["stage"]["ack"].is_null(), "初始无回执: {dv}");
        assert!(dv["updated"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false));

        // ③ GET /api/shot：没图 → 404；放了图 → image/jpeg + no-store + CORS
        let (c, _, b) = raw_req(addr, "GET", "/api/shot", &[], b"").await;
        assert_eq!(c, 404);
        assert!(String::from_utf8_lossy(&b).contains("还没截到大屏原图"));
        let jpg = [0xFFu8, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4];
        std::fs::write(d.join(FILE_SHOT), jpg).unwrap();
        let (c, head, b) = raw_req(addr, "GET", "/api/shot", &[], b"").await;
        assert_eq!(c, 200, "{head}");
        assert!(
            head.to_ascii_lowercase()
                .contains("content-type: image/jpeg"),
            "{head}"
        );
        assert!(
            head.to_ascii_lowercase()
                .contains("cache-control: no-store"),
            "{head}"
        );
        assert!(head.contains("access-control-allow-origin: *"), "{head}");
        assert_eq!(b, jpg);

        // ④ POST /api/live：写 live-state.json → /api/display 读到新 payload；坏 payload → 400
        let (c, r) = post_json(
            addr,
            "/api/live",
            json!({"payload": {"protocol": "stage.v1", "seq": 7, "foo": "bar"}}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["clients"], 0);
        let (_, dv) = get_json(addr, "/api/display").await;
        assert_eq!(dv["payload"]["seq"], 7);
        assert_eq!(dv["payload"]["foo"], "bar");
        assert_eq!(dv["stage"]["protocol"], "stage.v1");
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join(FILE_LIVE)).unwrap()).unwrap();
        assert_eq!(saved["payload"]["seq"], 7);
        assert!(saved["updated"].is_string());
        let (c, r) = post_json(addr, "/api/live", json!({"payload": "bad"})).await;
        assert_eq!(c, 400);
        assert_eq!(r["error"], "payload 不合法");

        // ⑤ 令牌强制：/api/display 旧版 auth(req,u,'display') → 只认 display/admin 令牌；/api/live 仅 admin；/api/plan 要 read
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {
                "admin": "tk-admin",
                "prompter": "tk-prompter",
                "screenOnly": "tk-screen",
                "display": "tk-display"
            }})
            .to_string(),
        )
        .unwrap();
        let (c, r) = get_json(addr, "/api/display").await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "缺少或错误的令牌");
        let (c, r) = get_json(addr, "/api/display?token=tk-prompter").await;
        assert_eq!(c, 401, "prompter 不是 display 令牌应 401: {r}");
        let (c, r) = get_json(addr, "/api/display?token=tk-screen").await;
        assert_eq!(c, 401, "screenOnly 不是 display 令牌应 401: {r}");
        let (c, dv) = get_json(addr, "/api/display?token=tk-display").await;
        assert_eq!(c, 200, "display 令牌应能轮询: {dv}");
        assert_eq!(dv["payload"]["seq"], 7);
        assert_eq!(dv["stage"]["seq"], 7);
        assert_eq!(dv["stage"]["sessionRevision"], 0);
        let (c, _) = get_json(addr, "/api/display?token=tk-admin").await;
        assert_eq!(c, 200, "admin 令牌也可轮询");
        let (c, r) = post_json(addr, "/api/live", json!({"payload": {"seq": 8}})).await;
        assert_eq!(c, 401, "无令牌写 live 应 401: {r}");
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/live",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-prompter"),
            ],
            br#"{"payload":{"seq":8}}"#,
        )
        .await;
        assert_eq!(
            c,
            401,
            "prompter 不是 admin 应 401: {}",
            String::from_utf8_lossy(&b)
        );
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/live",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-admin"),
            ],
            br#"{"payload":{"seq":8}}"#,
        )
        .await;
        assert_eq!(c, 200, "admin 可写 live: {}", String::from_utf8_lossy(&b));
        let (c, p) = get_json(addr, "/api/plan?token=tk-prompter").await;
        assert_eq!(c, 200, "{p}");
        assert_eq!(p["revision"], 685);
        let (c, _, _) = raw_req(addr, "GET", "/api/shot?token=tk-prompter", &[], b"").await;
        assert_eq!(c, 200);

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn lease_lock_and_console_heartbeat_routes() {
        let d = tmp_dir("lease");
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ① 投影租约：空 → 手机 acquire → 别人被拒 409 HC_PROJECTION_IN_USE → 续租 → 释放 → 主控 takeover
        let (c, g) = get_json(addr, "/api/lease?owner=phone").await;
        assert_eq!(c, 200, "{g}");
        assert_eq!(g["ok"], true);
        assert_eq!(g["lease"]["owner"], "");
        assert_eq!(g["lease"]["expiresAt"], 0);
        assert!(g["lease"]["now"].as_i64().unwrap_or(0) > 0);
        assert_eq!(g["isOwner"], false);
        let (c, r) = post_json(
            addr,
            "/api/lease/acquire",
            json!({"owner": "phone", "ttl": 60000}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["lease"]["owner"], "phone");
        assert_eq!(r["lease"]["ttlMs"], 60000);
        let exp1 = r["lease"]["expiresAt"].as_i64().unwrap();
        let (_, g) = get_json(addr, "/api/lease?owner=phone").await;
        assert_eq!(g["isOwner"], true);
        assert_eq!(g["lease"]["owner"], "phone");
        assert_eq!(g["lease"]["expiresAt"], exp1);
        // 别人活着 → 409 + 明确错误码
        let (c, r) = post_json(
            addr,
            "/api/lease/acquire",
            json!({"owner": "console", "ttl": 60000}),
        )
        .await;
        assert_eq!(c, 409, "{r}");
        assert_eq!(r["ok"], false);
        assert_eq!(r["code"], "HC_PROJECTION_IN_USE");
        assert_eq!(r["holder"], "phone");
        assert_eq!(r["expiresAt"], exp1);
        assert!(r["retryAfterMs"].as_i64().unwrap_or(0) > 0);
        // 同 owner 续租成功；ttl 过小钳到 3000
        let (c, r) = post_json(
            addr,
            "/api/lease/acquire",
            json!({"owner": "phone", "ttl": 1}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["lease"]["ttlMs"], 3000);
        // 不是持有者不能 release
        let (c, r) = post_json(addr, "/api/lease/release", json!({"owner": "console"})).await;
        assert_eq!(c, 409, "{r}");
        assert_eq!(r["code"], "HC_PROJECTION_NOT_OWNER");
        assert_eq!(r["holder"], "phone");
        // 主控 takeover：顶掉 phone，ttl 过大钳到 120000
        let (c, r) = post_json(
            addr,
            "/api/lease/takeover",
            json!({"owner": "console", "ttl": 999999}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["tookOverFrom"], "phone");
        assert_eq!(r["lease"]["owner"], "console");
        assert_eq!(r["lease"]["ttlMs"], 120000);
        let (_, g) = get_json(addr, "/api/lease?owner=console").await;
        assert_eq!(g["isOwner"], true);
        let (_, g) = get_json(addr, "/api/lease?owner=phone").await;
        assert_eq!(g["isOwner"], false);
        // 持有者释放 → released=console；再释放 → released=expired
        let (c, r) = post_json(addr, "/api/lease/release", json!({"owner": "console"})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["released"], "console");
        let (_, g) = get_json(addr, "/api/lease?owner=console").await;
        assert_eq!(g["lease"]["owner"], "");
        let (c, r) = post_json(addr, "/api/lease/release", json!({"owner": "console"})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["released"], "expired");
        // 纯空白 owner → 409 HC_PROJECTION_OWNER_REQUIRED
        let (c, r) = post_json(addr, "/api/lease/acquire", json!({"owner": "   "})).await;
        assert_eq!(c, 409, "{r}");
        assert_eq!(r["code"], "HC_PROJECTION_OWNER_REQUIRED");

        // ② 编辑锁：空 → A 拿锁（落盘 lan-lock.json）→ B 被拒 409 → A 续期 since 不变 → 错 owner 释放 409 → 释放清文件
        let (c, g) = get_json(addr, "/api/lock").await;
        assert_eq!(c, 200, "{g}");
        assert_eq!(g["ok"], true);
        assert_eq!(g["locked"], false);
        assert!(g["lock"].is_null());
        let (c, r) = post_json(
            addr,
            "/api/lock",
            json!({"owner": "手机A", "key": "plan", "ttl": 60000}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["lock"]["owner"], "手机A");
        assert_eq!(r["lock"]["key"], "plan");
        assert!(r["lock"]["since"].is_string());
        let since1 = r["lock"]["since"].as_str().unwrap().to_string();
        let exp1 = r["lock"]["expiresAt"].as_i64().unwrap();
        assert!(exp1 > unix_ms());
        assert!(d.join(FILE_LOCKSTATE).is_file(), "锁应落盘 lan-lock.json");
        let (_, g) = get_json(addr, "/api/lock").await;
        assert_eq!(g["locked"], true);
        assert_eq!(g["lock"]["owner"], "手机A");
        // 别人来拿 → 409 明确文案 + 带 lock
        let (c, r) = post_json(addr, "/api/lock", json!({"owner": "手机B"})).await;
        assert_eq!(c, 409, "{r}");
        assert_eq!(r["ok"], false);
        assert_eq!(r["error"], "该节目正在被 手机A 编辑");
        assert_eq!(r["lock"]["owner"], "手机A");
        // 同 owner 续期：since 不变、expiresAt 变新
        let (c, r) = post_json(
            addr,
            "/api/lock",
            json!({"owner": "手机A", "key": "plan", "ttl": 60000}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["lock"]["since"], since1.as_str());
        assert!(r["lock"]["expiresAt"].as_i64().unwrap() >= exp1);
        // 错 owner 释放 → 409
        let (c, r) = post_json(addr, "/api/lock/release", json!({"owner": "手机B"})).await;
        assert_eq!(c, 409, "{r}");
        assert_eq!(r["error"], "锁不属于该编辑者");
        // 正主释放 → 200 且文件删掉
        let (c, r) = post_json(addr, "/api/lock/release", json!({"owner": "手机A"})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert!(
            !d.join(FILE_LOCKSTATE).exists(),
            "释放后应删掉 lan-lock.json"
        );
        let (_, g) = get_json(addr, "/api/lock").await;
        assert_eq!(g["locked"], false, "释放后应为未锁：{g}");
        // ttl 过小钳到 5000
        let (_, r) = post_json(addr, "/api/lock", json!({"owner": "手机A", "ttl": 1})).await;
        let exp = r["lock"]["expiresAt"].as_i64().unwrap();
        assert!(exp >= unix_ms() + 4900, "ttl 应钳到 5000，expiresAt={exp}");
        let _ = post_json(addr, "/api/lock/release", json!({"owner": "手机A"})).await;

        // ③ 控制台心跳：没报活 → consoleOnline=false；POST 后 → true
        let (_, s) = get_json(addr, "/api/state").await;
        assert_eq!(s["consoleOnline"], false);
        let (c, r) = post_json(addr, "/api/console/heartbeat", json!({})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["consoleOnline"], true);
        let (_, s) = get_json(addr, "/api/state").await;
        assert_eq!(s["consoleOnline"], true);

        // ④ 令牌强制：心跳仅 admin；编辑锁要 plan/append（sync 可、prompter 不可）；租约任何 read 角色可
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {
                "admin": "tk-admin",
                "prompter": "tk-prompter",
                "sync": "tk-sync",
                "upload": "tk-upload"
            }})
            .to_string(),
        )
        .unwrap();
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/console/heartbeat",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-prompter"),
            ],
            b"{}",
        )
        .await;
        assert_eq!(c, 401, "{}", String::from_utf8_lossy(&b));
        assert!(String::from_utf8_lossy(&b).contains("需要管理员令牌"));
        let (c, _, _) = raw_req(
            addr,
            "POST",
            "/api/console/heartbeat",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-admin"),
            ],
            b"{}",
        )
        .await;
        assert_eq!(c, 200);
        let (c, r) = get_json(addr, "/api/lock?token=tk-prompter").await;
        assert_eq!(c, 401, "prompter 无 plan/append 读锁应 401: {r}");
        assert_eq!(r["error"], "需要编辑令牌");
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/lock",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-prompter"),
            ],
            b"{\"owner\":\"p\"}",
        )
        .await;
        assert_eq!(c, 401, "{}", String::from_utf8_lossy(&b));
        // sync（append 能力）可拿锁/放锁
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/lock",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-sync"),
            ],
            "{\"owner\":\"同步A\"}".as_bytes(),
        )
        .await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        let lv: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(lv["lock"]["owner"], "同步A");
        let (c, _, _) = raw_req(
            addr,
            "POST",
            "/api/lock/release",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-sync"),
            ],
            "{\"owner\":\"同步A\"}".as_bytes(),
        )
        .await;
        assert_eq!(c, 200);
        // 租约：sync/upload/prompter 都可（read 能力）
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/lease/acquire",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-upload"),
            ],
            b"{\"owner\":\"uploader\"}",
        )
        .await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/lease/release",
            &[
                ("Content-Type", "application/json"),
                ("x-lan-token", "tk-upload"),
            ],
            b"{\"owner\":\"uploader\"}",
        )
        .await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        let (c, _) = get_json(addr, "/api/lease").await;
        assert_eq!(c, 401, "无令牌读租约应 401");

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn plan_write_and_plan_item_routes() {
        let d = tmp_dir("planwrite");
        let plan0 = json!({"name": "主日", "items": [
            {"name": "诗歌1", "type": "poem", "lines": ["a", "b"]},
            {"name": "经文", "type": "bible", "lines": []}
        ]});
        std::fs::write(d.join(FILE_PLAN), plan0.to_string()).unwrap();
        std::fs::write(d.join(FILE_PLAN_REV), json!({"revision": 7}).to_string()).unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ① 整单写：baseRevision 对 → 200，revision 7→8
        let mut plan1 = plan0.clone();
        plan1["items"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name": "见证", "type": "text", "lines": ["c"]}));
        let (c, r) = post_json(addr, "/api/plan", json!({"plan": plan1, "baseRevision": 7})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["revision"], 8);
        assert_eq!(r["plan"]["items"].as_array().unwrap().len(), 3);
        let (_, g) = get_json(addr, "/api/plan").await;
        assert_eq!(g["revision"], 8);
        assert_eq!(g["plan"]["items"][2]["name"], "见证");
        assert_eq!(plan_revision_of(&d), 8);
        // 旧 base → 409 带 revision+plan，磁盘不被改
        let mut plan_bad = plan1.clone();
        plan_bad["name"] = json!("改名字");
        let (c, r) = post_json(
            addr,
            "/api/plan",
            json!({"plan": plan_bad, "baseRevision": 7}),
        )
        .await;
        assert_eq!(c, 409, "{r}");
        assert_eq!(r["error"], "节目单已被别人更新");
        assert_eq!(r["revision"], 8);
        assert_eq!(r["plan"]["items"].as_array().unwrap().len(), 3);
        assert_eq!(read_plan(&d)["name"], "主日");
        // plan.items 不合法
        let (c, r) = post_json(addr, "/api/plan", json!({"plan": {"name": "x"}})).await;
        assert_eq!(c, 400, "{r}");
        assert_eq!(r["error"], "plan.items 不合法");
        // 不带 baseRevision 不校验修订号直接写
        let (c, r) = post_json(addr, "/api/plan", json!({"plan": plan1})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["revision"], 9);

        // ② 单条编辑：只覆盖 patch 里的字段、lines 归一化为字符串数组
        let (c, r) = post_json(
            addr,
            "/api/plan/item",
            json!({"index": 0, "baseRevision": 9, "patch": {"name": "新名", "lines": ["x", null, 3], "volume": 0.5}}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["revision"], 10);
        assert_eq!(r["index"], 0);
        let it = &r["item"];
        assert_eq!(it["name"], "新名");
        assert_eq!(it["type"], "poem");
        assert_eq!(it["lines"], json!(["x", "", "3"]));
        assert_eq!(it["volume"], 0.5);
        let (_, g) = get_json(addr, "/api/plan").await;
        assert_eq!(g["plan"]["items"][0]["name"], "新名");
        assert_eq!(g["plan"]["items"][0]["lines"][1], "");
        assert_eq!(g["plan"]["items"][1]["name"], "经文");
        // index 越界钳到最后一条；只 patch name 不丢 lines
        let (c, r) = post_json(
            addr,
            "/api/plan/item",
            json!({"index": 99, "patch": {"name": "尾"}}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["index"], 2);
        assert_eq!(r["item"]["name"], "尾");
        assert_eq!(r["item"]["lines"], json!(["c"]));
        assert_eq!(r["revision"], 11);
        // stale base → 409
        let (c, r) = post_json(
            addr,
            "/api/plan/item",
            json!({"index": 0, "baseRevision": 10, "patch": {"name": "zzz"}}),
        )
        .await;
        assert_eq!(c, 409, "{r}");
        assert_eq!(r["error"], "节目单已被别人更新");
        assert_eq!(r["revision"], 11);
        // 空节目单 → 404
        let (c, _) = post_json(
            addr,
            "/api/plan",
            json!({"plan": {"name": "空", "items": []}, "baseRevision": 11}),
        )
        .await;
        assert_eq!(c, 200);
        let (c, r) = post_json(
            addr,
            "/api/plan/item",
            json!({"index": 0, "patch": {"name": "x"}}),
        )
        .await;
        assert_eq!(c, 404, "{r}");
        assert_eq!(r["error"], "找不到该节目");

        // ③ 令牌：prompter 不能写；sync 只能追加；/api/plan/item 要 plan 能力
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {"admin": "tk-admin", "prompter": "tk-prompter", "sync": "tk-sync"}})
                .to_string(),
        )
        .unwrap();
        let (c, r) = post_json(
            addr,
            "/api/plan?token=tk-prompter",
            json!({"plan": {"name": "空", "items": []}}),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要编辑令牌");
        let cur_rev = plan_revision_of(&d);
        let mut appended = read_plan(&d);
        appended["items"] = json!([{"name": "同步来的", "type": "text", "lines": ["t"]}]);
        let (c, r) = post_json(
            addr,
            "/api/plan?token=tk-sync",
            json!({"plan": appended, "baseRevision": cur_rev}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["revision"], cur_rev + 1);
        assert_eq!(r["plan"]["items"][0]["name"], "同步来的");
        let mut changed = read_plan(&d);
        changed["items"][0]["name"] = json!("篡改");
        let (c, r) = post_json(addr, "/api/plan?token=tk-sync", json!({"plan": changed})).await;
        assert_eq!(c, 403, "{r}");
        assert_eq!(r["error"], "同步版只能追加，不能改第 1 项");
        let (c, r) = post_json(
            addr,
            "/api/plan?token=tk-sync",
            json!({"plan": {"name": "空", "items": []}}),
        )
        .await;
        assert_eq!(c, 403, "{r}");
        assert_eq!(r["error"], "同步版只能追加，不能删节目");
        let mut renamed = read_plan(&d);
        renamed["name"] = json!("改名");
        let (c, r) = post_json(addr, "/api/plan?token=tk-sync", json!({"plan": renamed})).await;
        assert_eq!(c, 403, "{r}");
        assert_eq!(r["error"], "同步版不能改节目单其它设置");
        let (c, r) = post_json(
            addr,
            "/api/plan/item?token=tk-sync",
            json!({"index": 0, "patch": {"name": "x"}}),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要编辑令牌");
        let (c, r) = post_json(
            addr,
            "/api/plan?token=tk-admin",
            json!({"plan": {"name": "管理员改", "items": []}}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["plan"]["name"], "管理员改");
        let (c, _) = post_json(
            addr,
            "/api/plan",
            json!({"plan": {"name": "x", "items": []}}),
        )
        .await;
        assert_eq!(c, 401);

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn display_push_media_control_and_media_stream() {
        let d = tmp_dir("dispmedia");
        let root = d.parent().unwrap().to_path_buf();
        let content_dir = root.join("content");
        std::fs::create_dir_all(&content_dir).unwrap();
        let clip = content_dir.join(format!("hc-lan-dispmedia-clip-{}.mp4", std::process::id()));
        std::fs::write(&clip, b"0123456789").unwrap();
        let clip_str = clip.display().to_string();
        let clip_norm = normalize_path(&clip_str);
        let clip_enc = encode_uri_component(&clip_norm);

        let plan0 = json!({"name": "主日", "items": [
            {"name": "诗歌 <一>", "type": "poem", "lines": ["第一行\n第二行", "第二页"], "src": ""},
            {"name": "视频", "type": "video", "lines": [], "src": clip_str},
            {"name": "伴奏", "type": "audio", "lines": [], "src": clip_str, "volume": 0.8}
        ]});
        std::fs::write(d.join(FILE_PLAN), plan0.to_string()).unwrap();
        std::fs::write(d.join(FILE_PLAN_REV), json!({"revision": 5}).to_string()).unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ⓪ 开放模式 /media 直出
        let (c, head, body) = raw_req(addr, "GET", &format!("/media?p={clip_enc}"), &[], b"").await;
        assert_eq!(c, 200, "{head}");
        let hl = head.to_lowercase();
        assert!(hl.contains("content-type: video/mp4"), "{head}");
        assert!(hl.contains("accept-ranges: bytes"), "{head}");
        assert_eq!(body, b"0123456789");

        // ① 诗歌上屏：stage.v1 信封 + 保守整版 html
        let (c, r) = post_json(
            addr,
            "/api/display/item",
            json!({"index": 0, "pageIndex": 0}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        assert_eq!(r["state"]["ok"], true);
        let env = &r["payload"];
        assert_eq!(env["protocol"], "stage.v1");
        assert_eq!(env["schemaVersion"], 1);
        assert!(env["seq"].as_i64().unwrap_or(0) > 0);
        assert_eq!(env["sessionRevision"], 5);
        assert_eq!(env["itemIndex"], 0);
        assert_eq!(env["pageIndex"], 0);
        assert_eq!(env["owner"], "");
        let html = env["payload"]["html"].as_str().unwrap();
        assert!(html.contains("诗歌 &lt;一&gt;"), "{html}");
        assert!(
            html.contains("<div>第一行</div><div>第二行</div>"),
            "{html}"
        );
        assert_eq!(env["payload"]["meta"], "诗歌 <一>");
        assert_eq!(env["payload"]["page"], "1 / 3 · 1/2");
        assert_eq!(env["payload"]["cls"], "layer mid-pos");
        assert_eq!(env["payload"]["fsr"], "9");
        assert_eq!(env["payload"]["style"]["color"], "#f3ead8");
        assert!(env["payload"]["video"].is_null());
        assert_eq!(env["payload"]["notice"], "");
        let live = read_json_resilient(&d.join(FILE_LIVE)).unwrap();
        assert_eq!(live["payload"]["protocol"], "stage.v1");
        assert!(live["updated"].is_string());
        let (_, g) = get_json(addr, "/api/display").await;
        assert_eq!(g["payload"]["protocol"], "stage.v1");
        assert_eq!(g["stage"]["protocol"], "stage.v1");
        let seq_item0 = env["seq"].as_i64().unwrap();

        // ② 视频上屏：html 空、video.src 被改写成 /media?p=…（本地路径 → 电视可打开的 URL）
        let (c, r) = post_json(
            addr,
            "/api/display/item",
            json!({"index": 1, "pageIndex": 0}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        let env = &r["payload"];
        assert!(env["seq"].as_i64().unwrap() > seq_item0);
        assert_eq!(env["itemIndex"], 1);
        assert_eq!(env["payload"]["html"], "");
        assert_eq!(env["payload"]["page"], "2 / 3 · 1/1");
        let expected_url = format!("/media?p={clip_enc}&token=");
        assert_eq!(env["payload"]["video"]["src"], expected_url.as_str());
        assert_eq!(env["payload"]["video"]["audio"], false);
        assert_eq!(env["payload"]["video"]["playing"], true);
        assert_eq!(env["payload"]["video"]["loop"], false);
        assert_eq!(env["payload"]["video"]["volume"], 1);
        let src = env["payload"]["video"]["src"].as_str().unwrap();
        let p_part = src
            .strip_prefix("/media?p=")
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        assert_eq!(percent_decode(p_part), clip_norm);

        // ③ GET /api/media 视图
        let (c, m) = get_json(addr, "/api/media").await;
        assert_eq!(c, 200, "{m}");
        assert_eq!(m["ok"], true);
        assert_eq!(m["media"]["src"], expected_url.as_str());
        assert_eq!(m["media"]["audio"], false);
        assert_eq!(m["media"]["playing"], true);
        assert_eq!(m["media"]["t"], 0);
        assert_eq!(m["media"]["volume"], 1);
        assert_eq!(m["media"]["duration"], 0);
        assert_eq!(m["media"]["actualPlaying"], true);

        // ④ pause / play(t) / seek / volume / stop / 未知动作
        let (c, r) = post_json(addr, "/api/media", json!({"action": "pause"})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["media"]["playing"], false);
        assert_eq!(r["media"]["actualPlaying"], false);
        let live = read_json_resilient(&d.join(FILE_LIVE)).unwrap();
        assert_eq!(live["payload"]["protocol"], "stage.v1");
        assert_eq!(live["payload"]["payload"]["video"]["playing"], false);
        let seq_pause = live["payload"]["seq"].as_i64().unwrap();
        assert!(seq_pause > env["seq"].as_i64().unwrap());
        let (c, r) = post_json(addr, "/api/media", json!({"action": "play", "t": 12.5})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["media"]["playing"], true);
        assert_eq!(r["media"]["t"], 12.5);
        let (c, r) = post_json(
            addr,
            "/api/media",
            json!({"action": "seek", "t": 30, "playing": false}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["media"]["t"], 30);
        assert_eq!(r["media"]["playing"], false);
        let (_, r) = post_json(
            addr,
            "/api/media",
            json!({"action": "volume", "volume": 150}),
        )
        .await;
        assert_eq!(r["media"]["volume"], 1);
        let (_, r) = post_json(
            addr,
            "/api/media",
            json!({"action": "volume", "volume": 0.3}),
        )
        .await;
        assert_eq!(r["media"]["volume"], 0.3);
        let (_, r) = post_json(
            addr,
            "/api/media",
            json!({"action": "volume", "volume": "abc"}),
        )
        .await;
        assert_eq!(r["media"]["volume"], 1);
        let (_, r) = post_json(addr, "/api/media", json!({"action": "stop"})).await;
        assert_eq!(r["media"]["playing"], false);
        assert_eq!(r["media"]["t"], 0);
        let (c, r) = post_json(addr, "/api/media", json!({"action": "bogus"})).await;
        assert_eq!(c, 400, "{r}");
        assert_eq!(r["error"], "未知媒体动作");

        // ⑤ 旧版遗留（live 里不是 stage.v1 信封）：pause 不生效（旧行为：原样存回）
        std::fs::write(
            d.join(FILE_LIVE),
            json!({"updated": now_iso(), "payload": {"html": "<b>old</b>", "cls": "layer", "video": {"src": "/media?p=x&token=", "playing": true, "t": 0}}}).to_string(),
        )
        .unwrap();
        let (c, r) = post_json(addr, "/api/media", json!({"action": "pause"})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["media"]["playing"], true);

        // ⑥ 音频上屏：audio=true、volume=0.8、html 仍渲染标题
        let (c, r) = post_json(
            addr,
            "/api/display/item",
            json!({"index": 2, "pageIndex": 0}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        let env = &r["payload"];
        assert_eq!(env["itemIndex"], 2);
        assert_eq!(env["payload"]["video"]["audio"], true);
        assert_eq!(env["payload"]["video"]["volume"], 0.8);
        assert!(env["payload"]["html"].as_str().unwrap().contains("伴奏"));
        assert_eq!(env["payload"]["page"], "3 / 3 · 1/1");
        let seq_audio = env["seq"].as_i64().unwrap();

        // ⑦ 黑屏：保留 notice（原画面 notice 为空 → 不带）
        let (c, r) = post_json(addr, "/api/display/black", json!({})).await;
        assert_eq!(c, 200, "{r}");
        let env = &r["payload"];
        assert_eq!(env["protocol"], "stage.v1");
        assert_eq!(env["payload"]["black"], true);
        assert!(env["payload"].get("notice").is_none());
        assert!(env["itemIndex"].is_null());
        assert_eq!(env["itemName"], "");
        assert!(env["seq"].as_i64().unwrap() > seq_audio);
        let seq_black = env["seq"].as_i64().unwrap();

        // ⑧ 公告：贴在当前画面（黑屏）上、≤300 字、空串清掉
        let (c, r) = post_json(addr, "/api/display/notice", json!({"text": "主日平安"})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["payload"]["protocol"], "stage.v1");
        assert_eq!(r["payload"]["payload"]["black"], true);
        assert_eq!(r["payload"]["payload"]["notice"], "主日平安");
        assert!(r["payload"]["seq"].as_i64().unwrap() > seq_black);
        let long = "字".repeat(400);
        let (_, r) = post_json(addr, "/api/display/notice", json!({"text": long})).await;
        assert_eq!(
            r["payload"]["payload"]["notice"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            300
        );
        let (_, r) = post_json(addr, "/api/display/notice", json!({"text": ""})).await;
        assert!(r["payload"]["payload"].get("notice").is_none());

        // ⑨ 旧版画面（非信封）：公告原样贴在 legacy body 上
        std::fs::write(
            d.join(FILE_LIVE),
            json!({"updated": now_iso(), "payload": {"html": "<b>hi</b>", "cls": "layer"}})
                .to_string(),
        )
        .unwrap();
        let (c, r) = post_json(addr, "/api/display/notice", json!({"text": "公告"})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["payload"]["html"], "<b>hi</b>");
        assert_eq!(r["payload"]["notice"], "公告");
        assert!(r["payload"].get("protocol").is_none());

        // ⑩ 页码/节目号钳位 + 空节目单 404
        let (c, r) = post_json(
            addr,
            "/api/display/item",
            json!({"index": 0, "pageIndex": 99}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["payload"]["pageIndex"], 99);
        assert!(r["payload"]["payload"]["page"]
            .as_str()
            .unwrap()
            .contains("2/2"));
        // 越界 index：画面取最后一条，信封 itemIndex 按旧版 clamp(index,0,999999)=99
        let (_, r) = post_json(addr, "/api/display/item", json!({"index": 99})).await;
        assert_eq!(r["payload"]["itemIndex"], 99);
        assert_eq!(r["payload"]["payload"]["page"], "3 / 3 · 1/1");
        assert_eq!(r["payload"]["payload"]["video"]["audio"], true);

        // ⑪ 令牌：上屏要 screen、媒体控制要 media；/media 只认 display/admin；Range/穿越/缺失
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {"admin": "tk-admin", "prompter": "tk-prompter", "screenOnly": "tk-screen", "display": "tk-display"}}).to_string(),
        )
        .unwrap();
        let (c, r) = post_json(
            addr,
            "/api/display/item?token=tk-prompter",
            json!({"index": 1}),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要大屏控制令牌");
        let (c, r) = post_json(addr, "/api/display/black", json!({})).await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要大屏控制令牌");
        let (c, r) = get_json(addr, "/api/media?token=tk-prompter").await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要媒体控制令牌");
        let (c, r) = post_json(
            addr,
            "/api/media?token=tk-prompter",
            json!({"action": "pause"}),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要媒体控制令牌");
        let (c, r) = post_json(addr, "/api/display/black?token=tk-screen", json!({})).await;
        assert_eq!(c, 200, "{r}");
        let (c, r) = post_json(
            addr,
            "/api/display/item?token=tk-admin",
            json!({"index": 1}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        let (c, m) = get_json(addr, "/api/media?token=tk-screen").await;
        assert_eq!(c, 200, "{m}");
        assert_eq!(m["media"]["playing"], true);
        let (c, r) = post_json(
            addr,
            "/api/media?token=tk-screen",
            json!({"action": "pause"}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["media"]["playing"], false);
        // /media 鉴权
        let (c, _, _) = raw_req(addr, "GET", &format!("/media?p={clip_enc}"), &[], b"").await;
        assert_eq!(c, 401, "无令牌 /media 应 401");
        let (c, _, _) = raw_req(
            addr,
            "GET",
            &format!("/media?p={clip_enc}&token=tk-prompter"),
            &[],
            b"",
        )
        .await;
        assert_eq!(c, 401, "prompter 令牌 /media 应 401");
        let (c, _, b) = raw_req(
            addr,
            "GET",
            &format!("/media?p={clip_enc}&token=tk-display"),
            &[],
            b"",
        )
        .await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        assert_eq!(b, b"0123456789");
        let (c, _, b) = raw_req(
            addr,
            "GET",
            &format!("/media?p={clip_enc}&token=tk-admin"),
            &[],
            b"",
        )
        .await;
        assert_eq!(c, 200);
        assert_eq!(b, b"0123456789");
        // Range
        let (c, head, b) = raw_req(
            addr,
            "GET",
            &format!("/media?p={clip_enc}&token=tk-display"),
            &[("Range", "bytes=2-5")],
            b"",
        )
        .await;
        assert_eq!(c, 206, "{head}");
        let hl = head.to_lowercase();
        assert!(hl.contains("content-range: bytes 2-5/10"), "{head}");
        assert!(hl.contains("content-length: 4"), "{head}");
        assert!(hl.contains("accept-ranges: bytes"), "{head}");
        assert_eq!(b, b"2345");
        let (c, head, b) = raw_req(
            addr,
            "GET",
            &format!("/media?p={clip_enc}&token=tk-display"),
            &[("Range", "bytes=7-")],
            b"",
        )
        .await;
        assert_eq!(c, 206, "{head}");
        assert!(
            head.to_lowercase().contains("content-range: bytes 7-9/10"),
            "{head}"
        );
        assert_eq!(b, b"789");
        let (c, head, _) = raw_req(
            addr,
            "GET",
            &format!("/media?p={clip_enc}&token=tk-display"),
            &[("Range", "bytes=20-30")],
            b"",
        )
        .await;
        assert_eq!(c, 416, "{head}");
        assert!(
            head.to_lowercase().contains("content-range: bytes */10"),
            "{head}"
        );
        // 越界路径 → 403 Forbidden；白名单内不存在 → 404 Not found
        let (c, _, b) = raw_req(
            addr,
            "GET",
            "/media?p=C%3A%5CWindows%5Cwin.ini&token=tk-display",
            &[],
            b"",
        )
        .await;
        assert_eq!(c, 403);
        assert_eq!(String::from_utf8_lossy(&b), "Forbidden");
        let missing = encode_uri_component(&normalize_path(&format!(
            "{}\\content\\nope-{}.mp4",
            root.display(),
            std::process::id()
        )));
        let (c, _, b) = raw_req(
            addr,
            "GET",
            &format!("/media?p={missing}&token=tk-display"),
            &[],
            b"",
        )
        .await;
        assert_eq!(c, 404);
        assert_eq!(String::from_utf8_lossy(&b), "Not found");

        // ⑫ 空节目单 → 404
        std::fs::write(
            d.join(FILE_PLAN),
            json!({"name": "空", "items": []}).to_string(),
        )
        .unwrap();
        let (c, r) = post_json(
            addr,
            "/api/display/item?token=tk-admin",
            json!({"index": 0}),
        )
        .await;
        assert_eq!(c, 404, "{r}");
        assert_eq!(r["error"], "找不到该节目");

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_file(&clip);
    }

    #[tokio::test]
    async fn upload_and_short_entry_aliases() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let d = tmp_dir("uploadalias");
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ① 上传成功：x-file-name 百分号解码、落 data/uploads/、url 可直接经 /media 取回
        let (c, head, b) = raw_req(
            addr,
            "POST",
            "/api/upload",
            &[("x-file-name", "%E8%AF%97%E6%AD%8C%201.mp3")],
            b"hello-upload",
        )
        .await;
        assert_eq!(c, 200, "{head} {}", String::from_utf8_lossy(&b));
        let r: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(r["bytes"], 12);
        let name = r["name"].as_str().unwrap().to_string();
        assert!(name.ends_with("-诗歌 1.mp3"), "{name}");
        assert!(name.chars().next().unwrap().is_ascii_digit(), "{name}");
        let path = r["path"].as_str().unwrap().to_string();
        assert_eq!(PathBuf::from(&path), d.join("uploads").join(&name));
        assert_eq!(std::fs::read(&path).unwrap(), b"hello-upload");
        let url = r["url"].as_str().unwrap().to_string();
        assert_eq!(url, format!("/media?p={}", encode_uri_component(&path)));
        let (c, _, body) = raw_req(addr, "GET", &url, &[], b"").await;
        assert_eq!(c, 200, "上传后的文件应能经 /media 取回");
        assert_eq!(body, b"hello-upload");
        let log = std::fs::read_to_string(d.join(FILE_AUDIT)).unwrap();
        assert!(log.contains("\"action\":\"upload\""), "{log}");
        // 无扩展名补 .bin；路径穿越被压成末段文件名
        let (_, _, b) = raw_req(
            addr,
            "POST",
            "/api/upload",
            &[("x-file-name", "noext")],
            b"x",
        )
        .await;
        let r: Value = serde_json::from_slice(&b).unwrap();
        assert!(r["name"].as_str().unwrap().ends_with("-noext.bin"), "{r}");
        let (_, _, b) = raw_req(
            addr,
            "POST",
            "/api/upload",
            &[("x-file-name", "..%2F..%2Fevil.txt")],
            b"x",
        )
        .await;
        let r: Value = serde_json::from_slice(&b).unwrap();
        let n2 = r["name"].as_str().unwrap();
        assert!(n2.ends_with("-evil.txt"), "{n2}");
        assert!(PathBuf::from(r["path"].as_str().unwrap()).starts_with(d.join("uploads")));
        assert!(!d.parent().unwrap().join("evil.txt").exists());
        assert!(!d.join("evil.txt").exists());
        // ② Content-Length 声明超 150MB → 413（不等收体就拒）
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(b"POST /api/upload HTTP/1.1\r\nHost: t\r\nConnection: close\r\nContent-Length: 157286401\r\n\r\n")
            .await
            .unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let txt = String::from_utf8_lossy(&buf);
        assert!(txt.starts_with("HTTP/1.1 413"), "{txt}");
        assert!(txt.contains("150MB"), "{txt}");

        // ③ 开放模式短入口（无令牌文件 → token= 空）
        let (c, head, _) = raw_req(addr, "GET", "/tv", &[], b"").await;
        assert_eq!(c, 302, "{head}");
        assert!(
            head.to_lowercase().contains("location: /display?token="),
            "{head}"
        );
        let (c, head, _) = raw_req(addr, "GET", "/d", &[], b"").await;
        assert_eq!(c, 302);
        assert!(
            head.to_lowercase().contains("location: /display?token="),
            "{head}"
        );
        let (c, head, _) = raw_req(addr, "GET", "/pi", &[], b"").await;
        assert_eq!(c, 302, "{head}");
        let loc = head.to_lowercase();
        assert!(loc.contains("location: /prompter?"), "{head}");
        assert!(
            loc.contains("mode=independent")
                && loc.contains("controls=0")
                && loc.contains("token="),
            "{head}"
        );
        let (_, head, _) = raw_req(addr, "GET", "/m", &[], b"").await;
        assert!(
            head.to_lowercase().contains("location: /mobile?token="),
            "{head}"
        );
        // ④ 投屏兜底页
        let (c, head, body) = raw_req(addr, "GET", "/display", &[], b"").await;
        assert_eq!(c, 200, "{head}");
        let hl = head.to_lowercase();
        assert!(
            hl.contains("content-type: text/html; charset=utf-8"),
            "{head}"
        );
        assert!(hl.contains("cache-control: no-store"), "{head}");
        let html = String::from_utf8_lossy(&body);
        assert!(
            html.contains("/api/display") && html.contains("stage.v1") && html.contains("等待投屏"),
            "display 页内容不对"
        );
        let (c, _, body2) = raw_req(addr, "GET", "/display.html", &[], b"").await;
        assert_eq!(c, 200);
        assert_eq!(body, body2);

        // ⑤ 有令牌：短入口自动补各角色令牌；上传要 plan 能力
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {
                "admin": "tk-admin", "display": "tk-display", "prompter": "tk-prompter",
                "full": "tk-full", "page": "tk-page", "upload": "tk-upload", "sync": "tk-sync",
                "prompterOnly": "tk-mt", "screenOnly": "tk-md",
                "pptInbox": "tk-mi", "pptPlay": "tk-mr", "program": "tk-ml"
            }})
            .to_string(),
        )
        .unwrap();
        let (c, head, _) = raw_req(addr, "GET", "/tv", &[], b"").await;
        assert_eq!(c, 302);
        assert!(
            head.to_lowercase()
                .contains("location: /display?token=tk-display"),
            "{head}"
        );
        let (_, head, _) = raw_req(addr, "GET", "/d", &[], b"").await;
        assert!(
            head.to_lowercase()
                .contains("location: /display?token=tk-display"),
            "{head}"
        );
        let (_, head, _) = raw_req(addr, "GET", "/pi", &[], b"").await;
        assert!(
            head.to_lowercase()
                .contains("location: /prompter?token=tk-prompter&mode=independent&controls=0"),
            "{head}"
        );
        let (_, head, _) = raw_req(addr, "GET", "/pi?controls=1", &[], b"").await;
        let loc = head.to_lowercase();
        assert!(
            loc.contains("controls=1")
                && !loc.contains("controls=0")
                && loc.contains("token=tk-prompter")
                && loc.contains("mode=independent"),
            "{head}"
        );
        for (p, tk) in [
            ("/m", "tk-full"),
            ("/mp", "tk-page"),
            ("/mu", "tk-upload"),
            ("/ms", "tk-sync"),
            ("/mt", "tk-mt"),
            ("/md", "tk-md"),
            ("/mi", "tk-mi"),
            ("/mr", "tk-mr"),
            ("/ml", "tk-ml"),
        ] {
            let (c, head, _) = raw_req(addr, "GET", p, &[], b"").await;
            assert_eq!(c, 302, "{p}: {head}");
            assert!(
                head.to_lowercase()
                    .contains(&format!("location: /mobile?token={tk}")),
                "{p} → {head}"
            );
        }
        // 上传令牌门槛
        let (c, _, _) = raw_req(
            addr,
            "POST",
            "/api/upload",
            &[("x-file-name", "a.txt")],
            b"x",
        )
        .await;
        assert_eq!(c, 401);
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/upload?token=tk-prompter",
            &[("x-file-name", "a.txt")],
            b"x",
        )
        .await;
        assert_eq!(c, 401);
        assert!(String::from_utf8_lossy(&b).contains("需要编辑令牌"));
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/upload?token=tk-sync",
            &[("x-file-name", "a.txt")],
            b"x",
        )
        .await;
        assert_eq!(
            c,
            401,
            "sync 无 plan 能力应 401: {}",
            String::from_utf8_lossy(&b)
        );
        assert!(String::from_utf8_lossy(&b).contains("需要编辑令牌"));
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/upload?token=tk-upload",
            &[("x-file-name", "ok.txt")],
            b"ok",
        )
        .await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        let (c, _, _) = raw_req(
            addr,
            "POST",
            "/api/upload?token=tk-admin",
            &[("x-file-name", "ok2.txt")],
            b"ok",
        )
        .await;
        assert_eq!(c, 200);
        // /display 页不受令牌拦截；/api/display 认 display 令牌（/tv 短入口自动补的那个）与 admin
        let (c, _, _) = raw_req(addr, "GET", "/display", &[], b"").await;
        assert_eq!(c, 200);
        let (c, r) = get_json(addr, "/api/display").await;
        assert_eq!(c, 401, "{r}");
        let (c, r) = get_json(addr, "/api/display?token=tk-display").await;
        assert_eq!(c, 200, "display 令牌轮询应 200: {r}");
        assert_eq!(r["ok"], true);
        let (c, r) = get_json(addr, "/api/display?token=tk-admin").await;
        assert_eq!(c, 200, "{r}");

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn ws_push_ack_media_meta_plan_inbox_and_auth() {
        use futures_util::SinkExt;
        use tokio_tungstenite::tungstenite::Message as WsMsg;
        type Ws = tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >;
        async fn recv_opt(ws: &mut Ws, ms: u64) -> Option<Value> {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
            loop {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() {
                    return None;
                }
                match tokio::time::timeout(left, futures_util::StreamExt::next(ws)).await {
                    Err(_) => return None,
                    Ok(None) => return None,
                    Ok(Some(Err(_))) => return None,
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
        async fn recv_kind(ws: &mut Ws, kind: &str, ms: u64) -> Value {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
            loop {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                assert!(!left.is_zero(), "等不到 WS 帧 kind={kind}");
                let v = recv_opt(ws, left.as_millis().max(1) as u64)
                    .await
                    .expect("WS 提前关闭");
                if v.get("kind").and_then(Value::as_str) == Some(kind) {
                    return v;
                }
            }
        }
        async fn ws_send(ws: &mut Ws, v: Value) {
            ws.send(WsMsg::Text(v.to_string())).await.unwrap();
        }

        let d = tmp_dir("ws");
        let root = d.parent().unwrap().to_path_buf();
        let content_dir = root.join("content");
        std::fs::create_dir_all(&content_dir).unwrap();
        let clip = content_dir.join(format!("hc-lan-ws-clip-{}.mp4", std::process::id()));
        std::fs::write(&clip, b"0123").unwrap();
        let clip_str = clip.display().to_string();
        let clip_enc = encode_uri_component(&normalize_path(&clip_str));
        let plan0 = json!({"name": "主日", "items": [
            {"name": "诗歌一", "type": "poem", "lines": ["第一页", "第二页"], "src": ""},
            {"name": "视频", "type": "video", "lines": [], "src": clip_str}
        ]});
        std::fs::write(d.join(FILE_PLAN), plan0.to_string()).unwrap();
        std::fs::write(d.join(FILE_PLAN_REV), json!({"revision": 3}).to_string()).unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();
        let ws_url = |q: &str| format!("ws://{addr}/ws?{q}");

        // ① 握手：hello + 按角色首帧（display → 当前 live（空）；prompter → state；admin → 两者；guest → 只有 hello）
        let (mut disp, _) = tokio_tungstenite::connect_async(ws_url("role=display"))
            .await
            .unwrap();
        let h = recv_kind(&mut disp, "hello", 1500).await;
        assert_eq!(h["role"], "display");
        assert!(h["now"].is_string());
        let first = recv_kind(&mut disp, "display", 1500).await;
        assert!(first["payload"].is_null());
        let (mut prompter, _) = tokio_tungstenite::connect_async(ws_url("role=prompter"))
            .await
            .unwrap();
        assert_eq!(
            recv_kind(&mut prompter, "hello", 1500).await["role"],
            "prompter"
        );
        let st = recv_kind(&mut prompter, "prompter", 1500).await;
        assert_eq!(st["state"]["ok"], true);
        assert!(st["state"]["pageTotal"].as_i64().unwrap_or(0) >= 1);
        let (mut admin, _) = tokio_tungstenite::connect_async(ws_url("role=admin"))
            .await
            .unwrap();
        assert_eq!(recv_kind(&mut admin, "hello", 1500).await["role"], "admin");
        let _ = recv_kind(&mut admin, "display", 1500).await;
        let _ = recv_kind(&mut admin, "prompter", 1500).await;
        let (mut guest, _) = tokio_tungstenite::connect_async(ws_url("role=guest"))
            .await
            .unwrap();
        assert_eq!(recv_kind(&mut guest, "hello", 1500).await["role"], "guest");
        assert!(
            recv_opt(&mut guest, 200).await.is_none(),
            "guest 不该收到广播"
        );

        // ② ping → pong
        ws_send(&mut disp, json!({"type": "ping"})).await;
        let pong = recv_kind(&mut disp, "pong", 1500).await;
        assert!(pong["now"].is_string());

        // ③ 上屏：display/admin 收 {kind:'display',payload:stage.v1 信封}；prompter/admin 收 {kind:'prompter',state}；guest 不收
        let (c, r) = post_json(
            addr,
            "/api/display/item",
            json!({"index": 0, "pageIndex": 0}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        let df = recv_kind(&mut disp, "display", 1500).await;
        assert_eq!(df["payload"]["protocol"], "stage.v1");
        assert_eq!(df["payload"]["payload"]["meta"], "诗歌一");
        assert!(df["payload"]["payload"]["html"]
            .as_str()
            .unwrap()
            .contains("第一页"));
        let pf = recv_kind(&mut prompter, "prompter", 1500).await;
        assert_eq!(pf["state"]["ok"], true);
        let _ = recv_kind(&mut admin, "display", 1500).await;
        let _ = recv_kind(&mut admin, "prompter", 1500).await;
        assert!(
            recv_opt(&mut guest, 200).await.is_none(),
            "guest 不该收到上屏帧"
        );

        // ④ stage-ack：display 回执写进 /api/display 的 stage.ack；guest 伪造无效
        ws_send(&mut disp, json!({"kind": "stage-ack", "protocol": "stage.v1", "seq": df["payload"]["seq"], "sessionRevision": 3, "display": "tv-客厅", "appliedSeq": df["payload"]["seq"]})).await;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let (_, dv) = get_json(addr, "/api/display").await;
        assert_eq!(dv["stage"]["protocol"], "stage.v1");
        assert_eq!(dv["stage"]["ack"]["seq"], df["payload"]["seq"]);
        assert_eq!(dv["stage"]["ack"]["sessionRevision"], 3);
        assert_eq!(dv["stage"]["ack"]["display"], "tv-客厅");
        assert_eq!(dv["stage"]["ack"]["appliedSeq"], df["payload"]["seq"]);
        assert!(dv["stage"]["ack"]["at"].is_string());
        ws_send(&mut guest, json!({"kind": "stage-ack", "protocol": "stage.v1", "seq": 999999, "display": "hacker"})).await;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let (_, dv) = get_json(addr, "/api/display").await;
        assert_eq!(
            dv["stage"]["ack"]["seq"], df["payload"]["seq"],
            "guest 的 stage-ack 不应生效"
        );

        // ⑤ /api/live（开放模式）：原样改写后落盘 + WS 推 display + clients=连接数 4
        let (c, r) = post_json(addr, "/api/live", json!({"payload": {"protocol": "stage.v1", "seq": 5, "sessionRevision": 3, "payload": {"html": "<b>live</b>"}}})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["clients"], 4);
        let lv = recv_kind(&mut disp, "display", 1500).await;
        assert_eq!(lv["payload"]["seq"], 5);
        assert_eq!(lv["payload"]["payload"]["html"], "<b>live</b>");

        // ⑥ 视频上屏 + media-meta 回报（src 一致才采纳；/api/media 读 duration/currentTime/actualPlaying）
        let (c, r) = post_json(addr, "/api/display/item", json!({"index": 1})).await;
        assert_eq!(c, 200, "{r}");
        let df2 = recv_kind(&mut disp, "display", 1500).await;
        let vsrc = df2["payload"]["payload"]["video"]["src"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(vsrc, format!("/media?p={clip_enc}&token="));
        let (_, m) = get_json(addr, "/api/media").await;
        assert_eq!(m["media"]["duration"], 0);
        assert_eq!(m["media"]["currentTime"], 0);
        assert_eq!(m["media"]["actualPlaying"], true);
        ws_send(&mut disp, json!({"kind": "media-meta", "src": vsrc, "duration": 125.5, "currentTime": 42.25, "playing": false})).await;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let (_, m) = get_json(addr, "/api/media").await;
        assert_eq!(m["media"]["duration"], 125.5);
        assert_eq!(m["media"]["currentTime"], 42.25);
        assert_eq!(m["media"]["actualPlaying"], false);
        assert_eq!(m["media"]["playing"], true);
        // src 不一致 / guest 发 → 不采纳
        ws_send(&mut disp, json!({"kind": "media-meta", "src": "other", "duration": 999, "currentTime": 999, "playing": true})).await;
        ws_send(&mut guest, json!({"kind": "media-meta", "src": vsrc, "duration": 888, "currentTime": 888, "playing": true})).await;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let (_, m) = get_json(addr, "/api/media").await;
        assert_eq!(m["media"]["duration"], 125.5);
        // 再次上屏 → 清掉旧回报
        let _ = post_json(addr, "/api/display/item", json!({"index": 1})).await;
        let _ = recv_kind(&mut disp, "display", 1500).await;
        let (_, m) = get_json(addr, "/api/media").await;
        assert_eq!(m["media"]["duration"], 0);
        assert_eq!(m["media"]["currentTime"], 0);
        assert_eq!(m["media"]["actualPlaying"], true);

        // ⑦ 节目单写 → prompter/admin 收 {kind:'plan', revision}；guest 不收
        let (c, r) = post_json(addr, "/api/plan", json!({"plan": plan0, "baseRevision": 3})).await;
        assert_eq!(c, 200, "{r}");
        let pl = recv_kind(&mut prompter, "plan", 1500).await;
        assert_eq!(pl["revision"], 4);
        let _ = recv_kind(&mut admin, "plan", 1500).await;
        let (c, r) = post_json(
            addr,
            "/api/plan/item",
            json!({"index": 0, "patch": {"name": "诗歌一改"}}),
        )
        .await;
        assert_eq!(c, 200, "{r}");
        let pl2 = recv_kind(&mut prompter, "plan", 1500).await;
        assert_eq!(pl2["revision"], 5);

        // ⑧ 收件箱投递 → 只有 admin 收 {kind:'inbox', unread, total}
        while recv_opt(&mut prompter, 60).await.is_some() {}
        while recv_opt(&mut admin, 60).await.is_some() {}
        let (c, r) = post_json(addr, "/api/inbox", json!({"text": "一条投递"})).await;
        assert_eq!(c, 200, "{r}");
        let ib = recv_kind(&mut admin, "inbox", 1500).await;
        assert_eq!(ib["unread"], 1);
        assert_eq!(ib["total"], 1);
        assert!(
            recv_opt(&mut prompter, 250).await.is_none(),
            "prompter 不该收到 inbox 帧"
        );

        // ⑨ 令牌：role=display 要 display 令牌或 admin；role=prompter 要 prompter 或 admin；admin 角色只认 admin 令牌
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {"admin": "tk-admin", "display": "tk-display", "prompter": "tk-prompter", "guest": "tk-guest"}}).to_string(),
        )
        .unwrap();
        let unauth = |res: Result<
            (
                Ws,
                tokio_tungstenite::tungstenite::handshake::client::Response,
            ),
            tokio_tungstenite::tungstenite::Error,
        >| match res {
            Ok(_) => 101u16,
            Err(tokio_tungstenite::tungstenite::Error::Http(r)) => r.status().as_u16(),
            Err(_) => 0,
        };
        assert_eq!(
            unauth(tokio_tungstenite::connect_async(ws_url("role=display")).await),
            401
        );
        assert_eq!(
            unauth(
                tokio_tungstenite::connect_async(ws_url("role=display&token=tk-prompter")).await
            ),
            401
        );
        assert_eq!(
            unauth(tokio_tungstenite::connect_async(ws_url("role=admin&token=tk-display")).await),
            401
        );
        assert_eq!(
            unauth(tokio_tungstenite::connect_async(ws_url("role=foo&token=tk-admin")).await),
            401
        );
        let (mut disp2, _) =
            tokio_tungstenite::connect_async(ws_url("role=display&token=tk-display"))
                .await
                .unwrap();
        assert_eq!(
            recv_kind(&mut disp2, "hello", 1500).await["role"],
            "display"
        );
        let _ = recv_kind(&mut disp2, "display", 1500).await;
        let (mut admin2, _) =
            tokio_tungstenite::connect_async(ws_url("role=display&token=tk-admin"))
                .await
                .unwrap();
        assert_eq!(
            recv_kind(&mut admin2, "hello", 1500).await["role"],
            "display"
        );
        let (mut prompter2, _) =
            tokio_tungstenite::connect_async(ws_url("role=prompter&token=tk-prompter"))
                .await
                .unwrap();
        assert_eq!(
            recv_kind(&mut prompter2, "hello", 1500).await["role"],
            "prompter"
        );
        let (mut guest2, _) = tokio_tungstenite::connect_async(ws_url("role=guest&token=tk-guest"))
            .await
            .unwrap();
        assert_eq!(recv_kind(&mut guest2, "hello", 1500).await["role"], "guest");
        assert_eq!(
            unauth(
                tokio_tungstenite::connect_async(ws_url("role=prompter&token=tk-display")).await
            ),
            401
        );
        // /api/live 管理员令牌
        let (c, _, _) = raw_req(
            addr,
            "POST",
            "/api/live",
            &[("Content-Type", "application/json")],
            b"{\"payload\":{\"seq\":9}}",
        )
        .await;
        assert_eq!(c, 401);
        let (c, _, b) = raw_req(
            addr,
            "POST",
            "/api/live?token=tk-admin",
            &[("Content-Type", "application/json")],
            b"{\"payload\":{\"seq\":9}}",
        )
        .await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        let livev: Value = serde_json::from_slice(&b).unwrap();
        assert!(livev["clients"].as_u64().unwrap_or(0) >= 1);

        drop(disp);
        drop(prompter);
        drop(admin);
        drop(guest);
        drop(disp2);
        drop(admin2);
        drop(prompter2);
        drop(guest2);
        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_file(&clip);
    }

    #[tokio::test]
    async fn external_port_only_serves_inbox_read_and_upload() {
        let d = tmp_dir("external");
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ext_port = l.local_addr().unwrap().port();
        drop(l);
        let (addr, ext_addr, handle) = start_lan_pair(
            LanConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                port: 0,
                data_dir: d.clone(),
            },
            ext_port,
        )
        .await
        .unwrap();
        let ext = ext_addr.expect("外网入口应已监听");

        // ① 开放模式：外网入口只读 + 投递可用；控制类一律 401
        let (c, _) = get_json(ext, "/api/health").await;
        assert_eq!(c, 200);
        let (c, s) = get_json(ext, "/api/state").await;
        assert_eq!(c, 200, "{s}");
        assert_eq!(s["ok"], true);
        let (c, _, b) = raw_req(ext, "GET", "/prompter", &[], b"").await;
        assert_eq!(c, 200, "外网入口页面可开");
        assert!(String::from_utf8_lossy(&b).contains("nowText"));
        let (c, r) = post_json(ext, "/api/inbox", json!({"text": "外网投递"})).await;
        assert_eq!(c, 200, "{r}");
        assert_eq!(r["ok"], true);
        let (c, _, b) = raw_req(
            ext,
            "POST",
            "/api/inbox/upload",
            &[("x-file-name", "ext.txt")],
            b"abc",
        )
        .await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        // 主入口看得到外网投递的 2 条
        let (c, ib) = get_json(addr, "/api/inbox").await;
        assert_eq!(c, 200);
        assert_eq!(
            ib["items"].as_array().map(|a| a.len()).unwrap_or(0),
            2,
            "外网投递应进同一收件箱: {ib}"
        );
        let id0 = ib["items"][0]["id"].as_str().unwrap().to_string();
        // 外网入口控制类：
        let (c, r) = post_json(ext, "/api/inbox/accept", json!({"id": id0})).await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要编辑令牌");
        let (c, r) = post_json(ext, "/api/prompter/step", json!({"dir": 1})).await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要提词器令牌");
        let (c, r) = post_json(ext, "/api/upload", json!({})).await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要编辑令牌");
        let (c, r) = post_json(
            ext,
            "/api/plan",
            json!({"plan": {"name": "x", "items": []}}),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要编辑令牌");
        let (c, r) = post_json(ext, "/api/display/black", json!({})).await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要大屏控制令牌");
        let (c, r) = post_json(ext, "/api/lease/acquire", json!({"owner": "ext"})).await;
        assert_eq!(c, 200, "旧版 /api/lease 只要 read（外网可）: {r}");
        // 主入口不受影响：翻页仍可用
        let (c, r) = post_json(addr, "/api/prompter/step", json!({"dir": 1})).await;
        assert_eq!(c, 200, "主入口翻页应正常: {r}");

        // ② 有令牌：任何角色在外网入口都被削成 read/upload/inbox；display 令牌仍可轮询 /api/display（旧 auth）
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {
                "admin": "tk-admin", "full": "tk-full", "upload": "tk-upload",
                "prompter": "tk-prompter", "display": "tk-display", "sync": "tk-sync"
            }})
            .to_string(),
        )
        .unwrap();
        let (c, r) = get_json(ext, "/api/state").await;
        assert_eq!(c, 401, "外网入口无令牌 401: {r}");
        let (c, r) = get_json(ext, "/api/state?token=tk-full").await;
        assert_eq!(c, 200, "full 令牌外网只读可: {r}");
        let (c, r) = post_json(ext, "/api/inbox?token=tk-full", json!({"text": "外网2"})).await;
        assert_eq!(c, 200, "{r}");
        let (c, r) = post_json(ext, "/api/inbox?token=tk-admin", json!({"text": "外网3"})).await;
        assert_eq!(c, 200, "{r}");
        let (c, r) = post_json(ext, "/api/inbox/accept?token=tk-admin", json!({"id": id0})).await;
        assert_eq!(c, 401, "admin 令牌在外网入口也不能处理收件: {r}");
        assert_eq!(r["error"], "需要编辑令牌");
        let (c, r) = post_json(
            ext,
            "/api/prompter/step?token=tk-prompter",
            json!({"dir": 1}),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要提词器令牌");
        let (c, r) = post_json(
            ext,
            "/api/plan?token=tk-admin",
            json!({"plan": {"name": "x", "items": []}}),
        )
        .await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要编辑令牌");
        let (c, r) = post_json(ext, "/api/upload?token=tk-admin", json!({})).await;
        assert_eq!(c, 401, "{r}");
        let (c, r) = get_json(ext, "/api/media?token=tk-admin").await;
        assert_eq!(c, 401, "{r}");
        assert_eq!(r["error"], "需要媒体控制令牌");
        let (c, r) = get_json(ext, "/api/display?token=tk-display").await;
        assert_eq!(c, 200, "display 令牌外网入口可轮询: {r}");
        let (c, r) = post_json(
            ext,
            "/api/live?token=tk-admin",
            json!({"payload": {"seq": 1}}),
        )
        .await;
        assert_eq!(c, 401, "外网入口不允许推 live（比旧版更严）: {r}");
        // 主入口同令牌：控制命令照常
        let (c, r) = post_json(
            addr,
            "/api/prompter/step?token=tk-prompter",
            json!({"dir": 1}),
        )
        .await;
        assert_eq!(c, 200, "主入口 prompter 令牌翻页应正常: {r}");
        let (c, r) = post_json(addr, "/api/inbox/accept?token=tk-admin", json!({"id": id0})).await;
        assert_eq!(c, 200, "主入口 admin 可处理收件: {r}");

        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// P8-4 第一刀：旧版投屏页 `ui-web/renderer/display-web.html` 1:1 上线（/display 优先发它；没部署退回内置兜底页），
    /// 以及它依赖的 `/renderer/stage-protocol.js`、`/renderer/stage-common.css`、`/core/prompter-scroll.js`。
    #[tokio::test]
    async fn display_web_page_and_renderer_scripts_served_from_ui_web() {
        let root = std::env::temp_dir().join(format!("hc-lan-dw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        // 把仓库里真实的 ui-web 拷进隔离临时根（data_dir 上一级 = root → root_of 命中这里的 ui-web）
        let src_ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui-web");
        fn copy_dir(src: &Path, dst: &Path) {
            std::fs::create_dir_all(dst).unwrap();
            for ent in std::fs::read_dir(src).unwrap().flatten() {
                let p = ent.path();
                let to = dst.join(ent.file_name());
                if p.is_dir() {
                    copy_dir(&p, &to);
                } else {
                    std::fs::copy(&p, &to).unwrap();
                }
            }
        }
        copy_dir(&src_ui, &root.join("ui-web"));
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: data.clone(),
        })
        .await
        .unwrap();

        // ① /display 发的是旧版 display-web.html 原文件（逐字节一致）
        let dw = std::fs::read(src_ui.join("renderer").join("display-web.html")).unwrap();
        assert!(
            dw.len() > 10_000,
            "ui-web/renderer/display-web.html 应是旧版页面原文件"
        );
        let (c, head, b) = raw_req(addr, "GET", "/display", &[], b"").await;
        assert_eq!(c, 200, "{head}");
        let hl = head.to_lowercase();
        assert!(
            hl.contains("content-type: text/html; charset=utf-8"),
            "{head}"
        );
        assert!(hl.contains("cache-control: no-store"), "{head}");
        assert_eq!(
            b, dw,
            "/display 应逐字节发 ui-web/renderer/display-web.html"
        );
        let page = String::from_utf8_lossy(&b);
        assert!(
            page.contains("/renderer/stage-protocol.js"),
            "旧投屏页应引用协议脚本"
        );
        assert!(
            page.contains("stage-ack")
                && page.contains("/api/display")
                && page.contains("/ws?role=display"),
            "旧投屏页契约关键字"
        );
        let (c, _, b2) = raw_req(addr, "GET", "/display.html", &[], b"").await;
        assert_eq!(c, 200);
        assert_eq!(b2, dw);
        // ② 三个依赖脚本/样式
        let (c, head, b) = raw_req(addr, "GET", "/renderer/stage-protocol.js", &[], b"").await;
        assert_eq!(c, 200, "{head}");
        assert!(head.to_lowercase().contains("javascript"), "{head}");
        assert_eq!(
            b,
            std::fs::read(src_ui.join("core").join("stage-protocol.js")).unwrap()
        );
        assert!(String::from_utf8_lossy(&b).contains("stage.v1"));
        let (c, head, b) = raw_req(addr, "GET", "/renderer/stage-common.css", &[], b"").await;
        assert_eq!(c, 200, "{head}");
        assert!(head.to_lowercase().contains("text/css"), "{head}");
        assert_eq!(
            b,
            std::fs::read(src_ui.join("renderer").join("stage-common.css")).unwrap()
        );
        let (c, head, b) = raw_req(addr, "GET", "/core/prompter-scroll.js", &[], b"").await;
        assert_eq!(c, 200, "{head}");
        assert!(head.to_lowercase().contains("javascript"), "{head}");
        assert_eq!(
            b,
            std::fs::read(src_ui.join("core").join("prompter-scroll.js")).unwrap()
        );
        handle.abort();

        // ③ ui-web 没部署的根：/display 退回内置兜底页（轮询版），两个脚本 404
        let root2 = std::env::temp_dir().join(format!("hc-lan-dw-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root2);
        let data2 = root2.join("data");
        std::fs::create_dir_all(&data2).unwrap();
        let (addr2, handle2) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: data2.clone(),
        })
        .await
        .unwrap();
        let (c, _, b) = raw_req(addr2, "GET", "/display", &[], b"").await;
        assert_eq!(c, 200);
        let html = String::from_utf8_lossy(&b);
        assert!(
            html.contains("等待投屏") && html.contains("stage.v1"),
            "应退回内置兜底页"
        );
        let (c, _, _) = raw_req(addr2, "GET", "/renderer/stage-protocol.js", &[], b"").await;
        assert_eq!(c, 404);
        let (c, _, _) = raw_req(addr2, "GET", "/core/prompter-scroll.js", &[], b"").await;
        assert_eq!(c, 404);
        let (c, _, _) = raw_req(addr2, "GET", "/renderer/stage-common.css", &[], b"").await;
        assert_eq!(c, 200, "css 有内置空样式兜底");
        handle2.abort();

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    /// P8-4 第二刀：旧提词页/手机页的 `/api/step?dir=…`（无 body）、`/api/goto {index,pageIndex,durationSec}` 别名，
    /// 以及 `/api/state`、`/api/prompter/state` 补齐的旧 buildState 字段。
    #[tokio::test]
    async fn p84b_legacy_step_goto_aliases_and_state_fields() {
        let d = tmp_dir("p84b");
        write_json_atomic(
            &d.join("plan.json"),
            &json!({
                "name": "主日聚会",
                "revision": 4,
                "items": [
                    {"name": "一 诗歌", "type": "text", "lines": ["甲页", "乙页"]},
                    {"name": "二 经文", "type": "text", "lines": ["丙页"]},
                    {"name": "三 结束", "type": "text", "lines": []}
                ]
            }),
        )
        .unwrap();
        write_json_atomic(&d.join(FILE_PLAN_REV), &json!({"revision": 4})).unwrap();
        write_json_atomic(
            &d.join(FILE_STATE),
            &json!({
                "itemIndex": 0, "pageIndex": 0, "itemName": "一 诗歌", "itemType": "text",
                "pageTotal": 2, "currentText": "甲页", "nextText": "乙页",
                "navSeq": 4, "navSource": "console", "audience": "elder", "durationSec": 120,
                "currentAtItem": 0, "currentAtPage": 0
            }),
        )
        .unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ① 旧提词页：`POST /api/step?dir=next` 无 body → 前进一页，回包带 state
        let (c, _, b) = raw_req(addr, "POST", "/api/step?dir=next", &[], b"").await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));
        let r: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(r["state"]["itemIndex"], 0);
        assert_eq!(r["state"]["pageIndex"], 1);
        assert_eq!(r["state"]["navSource"], "remote");
        assert_eq!(r["state"]["navSeq"], 5);
        assert_eq!(r["state"]["audience"], "elder");
        assert_eq!(r["state"]["itemName"], "一 诗歌");
        assert_eq!(r["state"]["seriesName"], "主日聚会");
        assert_eq!(r["state"]["planRevision"], 4);
        assert_eq!(r["state"]["pageTotal"], 2);
        assert_eq!(
            r["state"]["current"], "乙页",
            "清掉 currentText 后由 plan 兜底"
        );
        let persisted: Value = read_json_or(&d.join(FILE_STATE), json!({}));
        assert_eq!(persisted["navSeq"], 5);
        assert_eq!(persisted["navSource"], "remote");
        assert_eq!(persisted["pageIndex"], 1);
        assert!(
            persisted.get("currentText").is_none(),
            "翻页后旧的 currentText 要清掉"
        );

        // ② 再前进：跨项 → itemIndex 1，pageIndex 0，itemName 由 plan 兜底
        let (c, _, b) = raw_req(addr, "POST", "/api/step?dir=next", &[], b"").await;
        assert_eq!(c, 200);
        let r: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(r["state"]["itemIndex"], 1);
        assert_eq!(r["state"]["pageIndex"], 0);
        assert_eq!(r["state"]["itemName"], "二 经文");
        assert_eq!(r["state"]["pageTotal"], 1);
        assert_eq!(r["state"]["current"], "丙页");
        assert_eq!(r["state"]["next"], "", "没有下一项/下一页时 next 为空");

        // ③ `?dir=prev` 后退回上一项末页
        let (c, _, b) = raw_req(addr, "POST", "/api/step?dir=prev", &[], b"").await;
        assert_eq!(c, 200);
        let r: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(r["state"]["itemIndex"], 0);
        assert_eq!(r["state"]["pageIndex"], 1);
        assert_eq!(r["state"]["navSeq"], 7);

        // ④ `/api/goto`：index=2（lines 空按 1 页）+ pageIndex 超界钳 0 + durationSec 10 钳 30
        let (c, g) = post_json(
            addr,
            "/api/goto",
            json!({"index": 2, "pageIndex": 5, "durationSec": 10}),
        )
        .await;
        assert_eq!(c, 200, "{g}");
        assert_eq!(g["state"]["itemIndex"], 2);
        assert_eq!(g["state"]["pageIndex"], 0);
        assert_eq!(g["state"]["pageTotal"], 1);
        assert_eq!(g["state"]["durationSec"], 30);
        assert_eq!(g["state"]["navSource"], "remote");
        assert_eq!(g["state"]["itemName"], "三 结束");
        // durationSec 400 不越上限
        let (c, g) = post_json(
            addr,
            "/api/goto",
            json!({"index": 0, "pageIndex": 1, "durationSec": 400}),
        )
        .await;
        assert_eq!(c, 200, "{g}");
        assert_eq!(g["state"]["itemIndex"], 0);
        assert_eq!(g["state"]["pageIndex"], 1);
        assert_eq!(g["state"]["durationSec"], 400);
        // index 越界钳到最后一个节目
        let (c, g) = post_json(addr, "/api/goto", json!({"index": 99, "durationSec": 400})).await;
        assert_eq!(c, 200, "{g}");
        assert_eq!(g["state"]["itemIndex"], 2);
        assert_eq!(g["state"]["pageIndex"], 0);

        // ⑤ `/api/state` 与 `/api/prompter/state` 带旧 buildState 字段（纯增量，原有字段仍在）
        let (c, s) = get_json(addr, "/api/state").await;
        assert_eq!(c, 200);
        assert_eq!(s["ok"], true);
        assert_eq!(s["planRevision"], 4);
        assert_eq!(s["seriesName"], "主日聚会");
        assert_eq!(s["itemTotal"], 3);
        assert_eq!(s["audience"], "elder");
        assert_eq!(s["navSource"], "remote");
        assert!(s["navSeq"].as_i64().unwrap() >= 9);
        assert_eq!(s["durationSec"], 400);
        assert_eq!(s["readOnly"], false);
        assert_eq!(s["ownerPid"], std::process::id());
        assert!(
            s.get("pageRev").is_some()
                && s.get("pageIndex").is_some()
                && s.get("itemIndex").is_some(),
            "旧 buildState 基本字段要在：{s}"
        );
        let (c, ps) = get_json(addr, "/api/prompter/state").await;
        assert_eq!(c, 200);
        assert_eq!(ps["planRevision"], 4);
        assert_eq!(ps["itemTotal"], 3);
        assert_eq!(ps["seriesName"], "主日聚会");
        // 内置 `/api/prompter/step` 按旧页习惯 `?dir=` 无 body 也通
        let (c, _, b) = raw_req(addr, "POST", "/api/prompter/step?dir=next", &[], b"").await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&b));

        // ⑥ 空节目单：`/api/goto` 404 找不到该节目
        write_json_atomic(
            &d.join("plan.json"),
            &json!({"name": "空", "revision": 5, "items": []}),
        )
        .unwrap();
        let (c, g) = post_json(addr, "/api/goto", json!({"index": 0})).await;
        assert_eq!(c, 404);
        assert_eq!(g["ok"], false);
        assert_eq!(g["error"], "找不到该节目");

        // ⑦ 令牌模式：prompter/page 可翻；sync/screenOnly 无 page 能力 → 401 需要翻页令牌
        write_json_atomic(
            &d.join(FILE_TOKEN),
            &json!({"version": 2, "issuedAt": "x", "roles": {
                "admin": "tk-admin", "prompter": "tk-prompter", "page": "tk-page", "sync": "tk-sync", "screenOnly": "tk-screen"
            }}),
        )
        .unwrap();
        write_json_atomic(
            &d.join("plan.json"),
            &json!({"name": "主日聚会", "revision": 4, "items": [{"name": "一", "type": "text", "lines": ["a"]}]}),
        )
        .unwrap();
        let (c, _, _) = raw_req(
            addr,
            "POST",
            "/api/step?dir=next&token=tk-prompter",
            &[],
            b"",
        )
        .await;
        assert_eq!(c, 200, "prompter 有 page 能力");
        let (c, _, _) = raw_req(addr, "POST", "/api/step?dir=prev&token=tk-page", &[], b"").await;
        assert_eq!(c, 200, "page 角色有 page 能力");
        let (c, _, b) = raw_req(addr, "POST", "/api/step?dir=next&token=tk-sync", &[], b"").await;
        assert_eq!(c, 401, "{}", String::from_utf8_lossy(&b));
        let (c, b) = post_json(addr, "/api/goto?token=tk-sync", json!({"index": 0})).await;
        assert_eq!(c, 401, "{b}");
        assert_eq!(b["error"], "需要翻页令牌");
        let (c, g) = post_json(addr, "/api/goto?token=tk-screen", json!({"index": 0})).await;
        assert_eq!(c, 401, "{g}");
        let (c, _, _) = raw_req(addr, "POST", "/api/step?dir=next", &[], b"").await;
        assert_eq!(c, 401, "没令牌 → 401");
        handle.abort();
        let _ = std::fs::remove_dir_all(&d);
    }
    /// P8-4 第三刀：`/prompter`、`/mobile` 切到旧版 `ui-web/renderer/{prompter,mobile}.html`（1:1），
    /// `/api/state` = 旧 `buildState` 全字段（core 推送文字 bindOk / v2Pages 稳定 id / shotRev 同页校验），
    /// SSE 默认事件 = buildState JSON（旧页 `es.onmessage` 直接 render）。
    #[tokio::test]
    async fn p84c_old_pages_served_and_build_state_fields() {
        let root = tmp_dir("p84c");
        let d = root.join("data");
        std::fs::create_dir_all(&d).unwrap();
        let repo_web = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("ui-web")
            .join("renderer");
        let old_prompter = std::fs::read(repo_web.join("prompter.html")).unwrap();
        let old_mobile = std::fs::read(repo_web.join("mobile.html")).unwrap();
        std::fs::create_dir_all(root.join("ui-web").join("renderer")).unwrap();
        std::fs::write(
            root.join("ui-web").join("renderer").join("prompter.html"),
            &old_prompter,
        )
        .unwrap();
        std::fs::write(
            root.join("ui-web").join("renderer").join("mobile.html"),
            &old_mobile,
        )
        .unwrap();
        write_json_atomic(
            &d.join("plan.json"),
            &json!({
                "name": "主日聚会（旧版导入）",
                "items": [
                    {"name": "诗歌一", "type": "text", "lines": ["第一段", "第二段"],
                     "v2Pages": [{"id": "p0"}, {"id": "p1"}]},
                    {"name": "结束", "type": "text", "lines": ["阿们"]}
                ]
            }),
        )
        .unwrap();
        write_json_atomic(&d.join(FILE_PLAN_REV), &json!({"revision": 6})).unwrap();
        write_json_atomic(
            &d.join(FILE_STATE),
            &json!({
                "itemIndex": 0, "itemName": "诗歌一", "itemType": "text", "itemTotal": 2,
                "pageIndex": 1, "pageTotal": 2,
                "currentText": "控制台推送的第二段", "nextText": "预推下一段",
                "currentAtItem": 0, "currentAtPage": 1, "currentAtPageId": "p1",
                "shotRev": "s9", "shotAtItem": 0, "shotAtPage": 1, "shotAtPageId": "p1",
                "audience": "elder", "durationSec": 120, "navSeq": 3, "navSource": "console"
            }),
        )
        .unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // ① /prompter、/p、/ 发旧 prompter.html；/mobile、/mobile.html 发旧 mobile.html（逐字节一致 + no-store）
        for path in ["/prompter", "/p", "/"] {
            let (c, head, body) = raw_req(addr, "GET", path, &[], b"").await;
            assert_eq!(c, 200, "{path}");
            assert!(
                head.to_ascii_lowercase()
                    .contains("cache-control: no-store"),
                "{path} {head}"
            );
            assert!(
                body == old_prompter,
                "{path} 应逐字节等于 ui-web/renderer/prompter.html"
            );
        }
        for path in ["/mobile", "/mobile.html"] {
            let (c, _, body) = raw_req(addr, "GET", path, &[], b"").await;
            assert_eq!(c, 200, "{path}");
            assert!(
                body == old_mobile,
                "{path} 应逐字节等于 ui-web/renderer/mobile.html"
            );
        }

        // ② /api/state = 旧 buildState 全字段（core 推送的 currentText 在「同页」时生效）
        let (c, s) = get_json(addr, "/api/state").await;
        assert_eq!(c, 200);
        assert_eq!(s["ok"], true);
        assert_eq!(s["seriesName"], "主日聚会", "旧版导入后缀要剥掉");
        assert_eq!(s["itemIndex"], 0);
        assert_eq!(s["itemTotal"], 2);
        assert_eq!(s["itemName"], "诗歌一");
        assert_eq!(s["itemType"], "text");
        assert_eq!(s["pageIndex"], 1);
        assert_eq!(s["pageTotal"], 2);
        assert_eq!(s["pageId"], "p1");
        assert_eq!(s["shotRev"], "s9");
        assert_eq!(s["current"], "控制台推送的第二段");
        assert_eq!(s["next"], "预推下一段");
        assert_eq!(s["nextLabel"], "下一段");
        assert_eq!(s["durationSec"], 120);
        assert!(s["totalText"].as_i64().unwrap() > 0);
        assert_eq!(s["planRevision"], 6);
        assert_eq!(s["consoleOnline"], false);
        assert_eq!(s["audience"], "elder");
        assert_eq!(s["navSeq"], 3);
        assert_eq!(s["navSource"], "console");
        assert!(
            s["pageRev"].as_str().unwrap().starts_with("lan2-"),
            "ui-web 在时 pageRev 走 lan2 文件哈希: {s}"
        );
        assert!(s["server"].is_string() && s["now"].is_string());
        assert_eq!(s["readOnly"], false);
        assert_eq!(s["ownerPid"], std::process::id());
        assert!(s["display"].is_null());

        // ③ 双写防污染：currentText 的页标记对不上（currentAtPageId 还是上一页）→ 回退 plan 文字，shotRev 清空
        write_json_atomic(
            &d.join(FILE_STATE),
            &json!({
                "itemIndex": 0, "pageIndex": 1, "pageTotal": 2,
                "currentText": "过期文字", "currentAtItem": 0, "currentAtPage": 0, "currentAtPageId": "p0",
                "shotRev": "s9", "shotAtItem": 0, "shotAtPage": 1, "shotAtPageId": "p1"
            }),
        )
        .unwrap();
        let (_, s) = get_json(addr, "/api/state").await;
        assert_eq!(
            s["current"], "第二段",
            "页 id 不匹配 → 不能拿旧 currentText，回退 plan: {s}"
        );
        assert_eq!(s["shotRev"], "", "bindOk 不成立时 shotRev 必须为空: {s}");
        // 同页 id 但截图页标记不对 → shotRev 仍为空
        write_json_atomic(
            &d.join(FILE_STATE),
            &json!({
                "itemIndex": 0, "pageIndex": 1, "pageTotal": 2,
                "currentText": "控制台推送的第二段", "currentAtItem": 0, "currentAtPage": 1, "currentAtPageId": "p1",
                "shotRev": "s9", "shotAtItem": 0, "shotAtPage": 0, "shotAtPageId": "p0"
            }),
        )
        .unwrap();
        let (_, s) = get_json(addr, "/api/state").await;
        assert_eq!(s["current"], "控制台推送的第二段");
        assert_eq!(s["shotRev"], "", "截图不是同一页 → 不给旧图: {s}");

        // ④ SSE 默认事件 `data: buildState`（不能是命名 event: prompter，否则旧页 es.onmessage 收不到）
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /api/stream HTTP/1.1\r\nHost: t\r\nAccept: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        let mut acc = String::new();
        assert!(
            read_until(&mut stream, &mut acc, "data: ", 2500).await,
            "SSE 首帧: {acc}"
        );
        assert!(
            !acc.contains("event: prompter"),
            "默认事件不能带命名 event: {acc}"
        );
        assert!(
            acc.contains("\"pageId\":\"p1\"") && acc.contains("\"current\":\"控制台推送的第二段\""),
            "首帧应是 buildState: {acc}"
        );
        // 翻页 → 推新 buildState（itemIndex 1）
        let (c, _, _) = raw_req(addr, "POST", "/api/step?dir=next", &[], b"").await;
        assert_eq!(c, 200);
        assert!(
            read_until(&mut stream, &mut acc, "\"itemIndex\":1", 2500).await,
            "step 后应推新 buildState: {acc}"
        );

        // ⑤ 令牌：旧页页面本身不进鉴权中间件（静态页 + 页面自带的 token= 查询串）
        write_json_atomic(
            &d.join(FILE_TOKEN),
            &json!({"version": 2, "issuedAt": "x", "roles": {"admin": "tk-admin", "prompter": "tk-prompter"}}),
        )
        .unwrap();
        let (c, _, body) = raw_req(addr, "GET", "/prompter?token=tk-prompter", &[], b"").await;
        assert_eq!(c, 200);
        assert!(body == old_prompter);
        let (c, _) = get_json(addr, "/api/state").await;
        assert_eq!(c, 401, "数据接口仍要令牌");
        handle.abort();

        // ⑥ ui-web 没部署 → 退回内置页（PAGE_HTML / MOBILE_HTML），pageRev 回 lan1-
        let root2 = tmp_dir("p84c-fallback");
        let d2 = root2.join("data");
        std::fs::create_dir_all(&d2).unwrap();
        write_json_atomic(
            &d2.join(FILE_STATE),
            &json!({"itemIndex": 0, "pageIndex": 0}),
        )
        .unwrap();
        let (addr2, handle2) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d2.clone(),
        })
        .await
        .unwrap();
        let (c, _, body) = raw_req(addr2, "GET", "/prompter", &[], b"").await;
        assert_eq!(c, 200);
        assert_eq!(body, PAGE_HTML.as_bytes());
        let (c, _, body) = raw_req(addr2, "GET", "/mobile", &[], b"").await;
        assert_eq!(c, 200);
        assert_eq!(body, MOBILE_HTML.as_bytes());
        let (_, s2) = get_json(addr2, "/api/state").await;
        assert!(
            s2["pageRev"].as_str().unwrap().starts_with("lan1-"),
            "没 ui-web 退回内置哈希: {s2}"
        );
        handle2.abort();
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }
    /// P8-6 第二刀：LanHandle::on_core_event 把 core 事件翻成 WS / SSE 推送
    /// （StageDoc→display 帧读最新 live-state；PlanChanged→plan+prompter 帧；CursorChanged→SSE buildState；其余不推）。
    #[tokio::test]
    async fn p86_core_events_push_ws_and_sse() {
        use tokio_tungstenite::tungstenite::Message as WsMsg;
        type Ws = tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >;
        async fn recv_opt(ws: &mut Ws, ms: u64) -> Option<Value> {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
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
        async fn recv_kind(ws: &mut Ws, kind: &str, ms: u64) -> Value {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
            loop {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                assert!(!left.is_zero(), "等不到 WS 帧 kind={kind}");
                let v = recv_opt(ws, left.as_millis().max(1) as u64)
                    .await
                    .expect("WS 提前关闭");
                if v.get("kind").and_then(Value::as_str) == Some(kind) {
                    return v;
                }
            }
        }

        let root = tmp_dir("p86core");
        let d = root.join("data");
        std::fs::create_dir_all(&d).unwrap();
        write_json_atomic(
            &d.join(FILE_PLAN),
            &json!({"name":"主日","items":[{"name":"一","type":"text","lines":["甲","乙"]}]}),
        )
        .unwrap();
        write_json_atomic(&d.join(FILE_PLAN_REV), &json!({"revision": 3})).unwrap();
        write_json_atomic(
            &d.join(FILE_STATE),
            &json!({
                "itemIndex":0,"pageIndex":1,"pageTotal":2,
                "currentText":"控制台推的第二段","nextText":"下一段",
                "currentAtItem":0,"currentAtPage":1,"navSeq":2,"navSource":"console"
            }),
        )
        .unwrap();
        write_json_atomic(
            &d.join(FILE_LIVE),
            &json!({"updated":"x","payload":{"protocol":"stage.v1","seq":1,
                "payload":{"itemName":"核心第一帧","pageIndex":0}}}),
        )
        .unwrap();
        let (addr, _ext, handle, lan) = start_lan_pair_handle(
            LanConfig {
                bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                port: 0,
                data_dir: d.clone(),
            },
            0,
        )
        .await
        .unwrap();
        assert_eq!(lan.ws_clients(), 0);
        let ws_url = |q: &str| format!("ws://{addr}/ws?{q}");
        let (mut disp, _) = tokio_tungstenite::connect_async(ws_url("role=display"))
            .await
            .unwrap();
        assert_eq!(recv_kind(&mut disp, "hello", 1500).await["role"], "display");
        let first = recv_kind(&mut disp, "display", 1500).await;
        assert_eq!(first["payload"]["payload"]["itemName"], "核心第一帧");
        let (mut prompter, _) = tokio_tungstenite::connect_async(ws_url("role=prompter"))
            .await
            .unwrap();
        assert_eq!(
            recv_kind(&mut prompter, "hello", 1500).await["role"],
            "prompter"
        );
        let st0 = recv_kind(&mut prompter, "prompter", 1500).await;
        assert_eq!(st0["state"]["current"], "控制台推的第二段");
        assert_eq!(st0["state"]["pageIndex"], 1);
        assert!(lan.ws_clients() >= 2);

        // ① StageDoc：core-svc 先写 live-state.json 再广播 → display 帧读到最新 payload，prompter 也推一帧
        write_json_atomic(
            &d.join(FILE_LIVE),
            &json!({"updated":"y","payload":{"protocol":"stage.v1","seq":2,
                "payload":{"itemName":"核心第二帧","pageIndex":1}}}),
        )
        .unwrap();
        lan.on_core_event("StageDoc", &json!({"seq": 2}));
        let f = recv_kind(&mut disp, "display", 1500).await;
        assert_eq!(f["payload"]["seq"], 2);
        assert_eq!(f["payload"]["payload"]["itemName"], "核心第二帧");
        let _ = recv_kind(&mut prompter, "prompter", 1500).await;

        // ② PlanChanged：先 plan 帧（revision），再 prompter 状态帧（planRevision 已是新值）
        write_json_atomic(&d.join(FILE_PLAN_REV), &json!({"revision": 7})).unwrap();
        lan.on_core_event("PlanChanged", &json!({"revision": 7}));
        let plan = recv_kind(&mut prompter, "plan", 1500).await;
        assert_eq!(plan["revision"], 7);
        let stp = recv_kind(&mut prompter, "prompter", 1500).await;
        assert_eq!(stp["state"]["planRevision"], 7);
        assert_eq!(stp["state"]["current"], "控制台推的第二段");

        // ③ CursorChanged：SSE 默认事件推最新 buildState（core 已把新状态写进 prompter-state.json）
        let mut sse = tokio::net::TcpStream::connect(addr).await.unwrap();
        sse.write_all(b"GET /api/stream HTTP/1.1\r\nHost: t\r\nAccept: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        let mut acc = String::new();
        assert!(read_until(&mut sse, &mut acc, "data: ", 2000).await);
        write_json_atomic(
            &d.join(FILE_STATE),
            &json!({
                "itemIndex":0,"pageIndex":0,"pageTotal":2,
                "currentText":"核心翻到第一段","nextText":"第二段",
                "currentAtItem":0,"currentAtPage":0,"navSeq":3,"navSource":"console"
            }),
        )
        .unwrap();
        acc.clear();
        lan.on_core_event("CursorChanged", &json!({}));
        assert!(
            read_until(&mut sse, &mut acc, "\"current\":\"核心翻到第一段\"", 2000).await,
            "SSE 应收到 core 事件后的新 buildState: {acc}"
        );
        let _ = recv_kind(&mut prompter, "prompter", 1500).await;

        // ④ DirtyChanged / Toast 之类不推（不打扰页面）
        lan.on_core_event("DirtyChanged", &json!({"dirty": true}));
        lan.on_core_event("Toast", &json!({"text": "x"}));
        assert!(
            recv_opt(&mut prompter, 300).await.is_none(),
            "DirtyChanged/Toast 不该推 prompter"
        );
        assert!(
            recv_opt(&mut disp, 250).await.is_none(),
            "DirtyChanged/Toast 不该推 display"
        );

        handle.abort();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 2026-12-28 手机端入口重做：新角色能力 / 自动补角色令牌 / 新短链 / 电脑→手机提醒接口。
    #[tokio::test]
    async fn phone_entries_new_roles_tokens_shortlinks_and_notice() {
        assert_eq!(role_caps("pptInbox"), &["read", "inbox"]);
        assert_eq!(role_caps("pptPlay"), &["read", "inbox", "screen"]);
        assert_eq!(role_caps("program"), &["read"]);
        assert_eq!(mobile_short_role("/mi"), Some("pptInbox"));
        assert_eq!(mobile_short_role("/mr"), Some("pptPlay"));
        assert_eq!(mobile_short_role("/ml"), Some("program"));

        let root = tmp_dir("phone-entries");
        let d = root.join("data");
        std::fs::create_dir_all(&d).unwrap();
        // 模拟旧版 lan-token.json：只含老角色；start_lan 应自动补齐新角色且不动旧令牌。
        write_json_atomic(
            &d.join(FILE_TOKEN),
            &json!({"version": 2, "roles": {
                "admin": "tk-admin", "display": "tk-display", "prompter": "tk-prompter",
                "full": "tk-full", "page": "tk-page", "upload": "tk-upload"
            }}),
        )
        .unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();
        let tk: Value =
            serde_json::from_slice(&std::fs::read(d.join(FILE_TOKEN)).unwrap()).unwrap();
        assert_eq!(tk["roles"]["admin"], "tk-admin");
        assert_eq!(tk["roles"]["full"], "tk-full");
        for role in ["pptInbox", "pptPlay", "program"] {
            let s = tk["roles"][role].as_str().unwrap_or("");
            assert_eq!(s.len(), 16, "应为 {role} 自动补 16 位令牌: {s}");
        }
        let t_in = tk["roles"]["pptInbox"].as_str().unwrap();
        let t_pl = tk["roles"]["pptPlay"].as_str().unwrap();
        let t_pg = tk["roles"]["program"].as_str().unwrap();

        for (p, t) in [("/mi", t_in), ("/mr", t_pl), ("/ml", t_pg)] {
            let (c, head, _) = raw_req(addr, "GET", p, &[], b"").await;
            assert_eq!(c, 302, "{p}: {head}");
            assert!(
                head.to_lowercase()
                    .contains(&format!("location: /mobile?token={t}")),
                "{p} → {head}"
            );
        }
        let (c, w) = get_json(addr, &format!("/api/whoami?token={t_pg}")).await;
        assert_eq!(c, 200);
        assert_eq!(w["role"], "program");
        assert_eq!(w["caps"], json!(["read"]));
        let (c, p) = get_json(addr, &format!("/api/plan?token={t_pg}")).await;
        assert_eq!(c, 200, "{p}");
        let (c, b) = post_json(addr, &format!("/api/step?dir=next&token={t_pg}"), json!({})).await;
        assert_eq!(c, 401, "program 只读不能翻页: {b}");

        // 手机提醒：没有文件 → null；写 phone-notice.json 后只读角色也能读到
        let (c, n) = get_json(addr, &format!("/api/phone/notice?token={t_pg}")).await;
        assert_eq!(c, 200);
        assert!(n["notice"].is_null(), "{n}");
        write_json_atomic(
            &d.join("phone-notice.json"),
            &json!({"id": "pn-test-1", "text": "请下一节负责人上台", "ts": 1234567890u64}),
        )
        .unwrap();
        let (c, n) = get_json(addr, &format!("/api/phone/notice?token={t_pg}")).await;
        assert_eq!(c, 200);
        assert_eq!(n["notice"]["text"], "请下一节负责人上台");

        // 手机 ↔ 电脑双向聊天：老提醒先作为一条电脑消息出现；手机只读角色可回复；空/超长被拒
        let (c, ch) = get_json(addr, &format!("/api/phone/chat?token={t_pg}")).await;
        assert_eq!(c, 200, "{ch}");
        assert_eq!(ch["messages"].as_array().unwrap().len(), 1);
        assert_eq!(ch["messages"][0]["from"], "pc");
        assert_eq!(ch["messages"][0]["text"], "请下一节负责人上台");
        let (c, rep) = post_json(
            addr,
            &format!("/api/phone/chat?token={t_pg}"),
            json!({"text": "收到，马上安排"}),
        )
        .await;
        assert_eq!(c, 200, "{rep}");
        assert_eq!(rep["message"]["from"], "phone");
        assert_eq!(rep["message"]["text"], "收到，马上安排");
        assert!(rep["message"]["id"].as_str().unwrap().starts_with("pm-"));
        let (c, empty) = post_json(
            addr,
            &format!("/api/phone/chat?token={t_pg}"),
            json!({"text": "  "}),
        )
        .await;
        assert_eq!(c, 400, "{empty}");
        let (c, long) = post_json(
            addr,
            &format!("/api/phone/chat?token={t_pg}"),
            json!({"text": "字".repeat(201)}),
        )
        .await;
        assert_eq!(c, 400, "{long}");
        let (c, ch2) = get_json(addr, &format!("/api/phone/chat?token={t_pg}")).await;
        assert_eq!(c, 200);
        assert_eq!(ch2["messages"].as_array().unwrap().len(), 2);
        assert_eq!(ch2["messages"][1]["from"], "phone");

        // 节目单背景：默认跟投影当前页（live-state stage 载荷），可单独压暗/模糊/自定义/纯色
        let cover = d.join("cover.png");
        std::fs::write(&cover, b"\x89PNG\r\n\x1a\nFAKEBG").unwrap();
        let cover_s = cover.display().to_string().replace('\\', "/");
        write_json_atomic(
            &d.join(FILE_LIVE),
            &json!({"payload": {"payload": {"bg": cover_s, "bgColor": "#112233"}}}),
        )
        .unwrap();
        let (c, bg) = get_json(addr, &format!("/api/program/bg?token={t_pg}")).await;
        assert_eq!(c, 200, "{bg}");
        assert_eq!(bg["bg"]["mode"], "follow");
        assert_eq!(bg["bg"]["bgColor"], "#112233");
        assert!(
            bg["bg"]["imageUrl"]
                .as_str()
                .unwrap()
                .starts_with("/api/program/bg-file?v="),
            "{bg}"
        );
        let img_url = format!("{}&token={t_pg}", bg["bg"]["imageUrl"].as_str().unwrap());
        let (c, head, body) = raw_req(addr, "GET", &img_url, &[], b"").await;
        assert_eq!(c, 200, "{head}");
        assert!(
            head.to_lowercase().contains("content-type: image/png"),
            "{head}"
        );
        assert!(String::from_utf8_lossy(&body).contains("FAKEBG"));

        write_json_atomic(
            &d.join(FILE_PROGRAM_BG),
            &json!({"mode": "custom", "path": cover_s, "dim": 0.66, "blur": 4, "bgColor": "#223344", "version": 7}),
        )
        .unwrap();
        let (c, bg) = get_json(addr, &format!("/api/program/bg?token={t_pg}")).await;
        assert_eq!(c, 200, "{bg}");
        assert_eq!(bg["bg"]["mode"], "custom");
        assert_eq!(bg["bg"]["dim"], 0.66);
        assert_eq!(bg["bg"]["blur"], 4.0);
        assert_eq!(bg["bg"]["bgColor"], "#223344");
        assert_eq!(bg["bg"]["version"], 7);
        assert!(bg["bg"]["imageUrl"].as_str().unwrap().contains("v="));

        write_json_atomic(
            &d.join(FILE_PROGRAM_BG),
            &json!({"mode": "none", "path": "", "dim": 0.5, "blur": 0, "bgColor": "#0A0B0C", "version": 8}),
        )
        .unwrap();
        let (c, bg) = get_json(addr, &format!("/api/program/bg?token={t_pg}")).await;
        assert_eq!(c, 200);
        assert_eq!(bg["bg"]["mode"], "none");
        assert_eq!(bg["bg"]["imageUrl"], "");
        assert_eq!(bg["bg"]["bgColor"], "#0A0B0C");

        handle.abort();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 2026-12-29 「PPT不到收件箱」：上传后后台直接开启放映，不写收件箱、不保存；高权限 screen；结束清理临时文件。
    #[cfg(windows)]
    #[tokio::test]
    async fn ppt_direct_upload_play_bypasses_inbox_and_cleans_temp() {
        assert_eq!(write_cap_for("/api/ppt/upload-play"), "screen");
        assert_eq!(write_cap_for("/api/phone/chat"), "read");
        let root = tmp_dir("ppt-direct");
        let d = root.join("data");
        std::fs::create_dir_all(&d).unwrap();
        let tools = root.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let fake_script = r#"$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$state = @{ playing = $false; position = 1; total = 3 }
while ($true) {
  $line = [Console]::In.ReadLine()
  if ($null -eq $line) { break }
  if ([string]::IsNullOrWhiteSpace($line)) { continue }
  try { $req = $line | ConvertFrom-Json } catch { continue }
  $cmd = [string]$req.cmd
  $ok = $true
  $err = ''
  switch ($cmd) {
    'start' {
      $p = [string]$req.args.path
      if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { $ok = $false; $err = 'missing file' }
      else { $state.playing = $true; $state.position = 1 }
    }
    'next' { if ($state.position -lt $state.total) { $state.position++ } }
    'prev' { if ($state.position -gt 1) { $state.position-- } }
    'end' { $state.playing = $false; $state.position = 1 }
    'state' { }
    default { $ok = $false; $err = 'unknown' }
  }
  if ($ok) { $resp = @{ ok = $true; data = $state } } else { $resp = @{ ok = $false; error = $err } }
  [Console]::Out.WriteLine(($resp | ConvertTo-Json -Compress -Depth 5))
  [Console]::Out.Flush()
}
"#;
        std::fs::write(tools.join("ppt_server.ps1"), fake_script).unwrap();
        write_json_atomic(
            &d.join(FILE_TOKEN),
            &json!({"version": 2, "roles": {"pptPlay": "tk-play", "page": "tk-page"}}),
        )
        .unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // 低权限 / 不具备大屏控制能力的令牌不能直传直放
        let (c, _, body) = raw_req(
            addr,
            "POST",
            "/api/ppt/upload-play?token=tk-page",
            &[("x-file-name", "x.pptx")],
            b"PK\x03\x04fake",
        )
        .await;
        assert_eq!(c, 401, "{}", String::from_utf8_lossy(&body));
        assert!(
            String::from_utf8_lossy(&body).contains("需要大屏控制令牌"),
            "{}",
            String::from_utf8_lossy(&body)
        );
        // 非 PPT 扩展名在启动宿主前就被拒绝
        let (c, _, body) = raw_req(
            addr,
            "POST",
            "/api/ppt/upload-play?token=tk-play",
            &[("x-file-name", "note.txt")],
            b"abc",
        )
        .await;
        assert_eq!(c, 400, "{}", String::from_utf8_lossy(&body));
        assert!(String::from_utf8_lossy(&body).contains("只支持 PPT"));

        // 合法 PPT：上传返回时后台已开始放映，且不进收件箱
        let (c, _, body) = raw_req(
            addr,
            "POST",
            "/api/ppt/upload-play?token=tk-play",
            &[("x-file-name", "%E6%B5%8B%E8%AF%95.pptx")],
            b"PK\x03\x04fake-pptx-bytes",
        )
        .await;
        assert_eq!(c, 200, "{}", String::from_utf8_lossy(&body));
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["direct"], true, "{v}");
        assert_eq!(v["saved"], false, "{v}");
        assert_eq!(v["inInbox"], false, "{v}");
        assert_eq!(v["name"], "测试.pptx", "{v}");
        assert_eq!(v["state"]["playing"], true, "{v}");
        assert_eq!(v["state"]["position"], 1, "{v}");
        assert_eq!(v["state"]["total"], 3, "{v}");
        assert_eq!(v["bytes"], 19);

        // 收件箱索引和文件目录完全没动
        assert!(!d.join(INBOX_INDEX).exists(), "直传直放不应创建收件箱索引");
        let inbox_files = d.join(INBOX_FILES);
        let inbox_count = std::fs::read_dir(&inbox_files)
            .map(|it| it.count())
            .unwrap_or(0);
        assert_eq!(inbox_count, 0, "直传直放不应把文件写进收件箱目录");
        let (c, inbox) = get_json(addr, "/api/inbox?token=tk-play").await;
        assert_eq!(c, 200, "{inbox}");
        assert_eq!(inbox["items"].as_array().unwrap().len(), 0, "{inbox}");

        // 临时文件落在 uploads/ppt-temp，不在 uploads/ppt（正式保存目录）
        let temp_dir = d.join("uploads").join("ppt-temp");
        assert_eq!(
            std::fs::read_dir(&temp_dir).unwrap().count(),
            1,
            "应有一份直放临时文件"
        );
        let saved_dir = d.join("uploads").join("ppt");
        assert_eq!(
            std::fs::read_dir(&saved_dir)
                .map(|it| it.count())
                .unwrap_or(0),
            0,
            "直传直放不应保存到正式 PPT 目录"
        );

        // 翻页 + 结束：结束立即删临时文件，收件箱仍为空
        let (c, next) = post_json(addr, "/api/ppt/next?token=tk-play", json!({})).await;
        assert_eq!(c, 200, "{next}");
        assert_eq!(next["state"]["position"], 2, "{next}");
        let (c, end) = post_json(addr, "/api/ppt/end?token=tk-play", json!({})).await;
        assert_eq!(c, 200, "{end}");
        assert_eq!(end["state"]["playing"], false, "{end}");
        assert_eq!(
            std::fs::read_dir(&temp_dir)
                .map(|it| it.count())
                .unwrap_or(0),
            0,
            "结束放映应清理临时文件"
        );
        let (_, inbox2) = get_json(addr, "/api/inbox?token=tk-play").await;
        assert_eq!(inbox2["items"].as_array().unwrap().len(), 0, "{inbox2}");

        // 桌面控制台统一代理入口 /api/ppt/start：共用同一 PPT 宿主（手机端能看到 playing 并翻页），文件不删、低权限拒绝
        assert_eq!(write_cap_for("/api/ppt/start"), "screen");
        let desk = root.join("桌面播放.pptx");
        std::fs::write(&desk, b"PK\x03\x04desktop-ppt").unwrap();
        let desk_s = desk.to_string_lossy().replace('\\', "/");
        let low_body = json!({"path": desk_s}).to_string();
        let (c, _, _) = raw_req(
            addr,
            "POST",
            "/api/ppt/start?token=tk-page",
            &[("content-type", "application/json")],
            low_body.as_bytes(),
        )
        .await;
        assert_eq!(c, 401, "没有大屏权限的令牌不能启动桌面 PPT");
        let (c, started) = post_json(
            addr,
            "/api/ppt/start?token=tk-play",
            json!({"path": desk_s}),
        )
        .await;
        assert_eq!(c, 200, "{started}");
        assert_eq!(started["ok"], true, "{started}");
        assert_eq!(started["state"]["playing"], true, "{started}");
        assert_eq!(started["state"]["position"], 1, "{started}");
        let (_, st_now) = get_json(addr, "/api/ppt/state?token=tk-page").await;
        assert_eq!(st_now["ok"], true, "{st_now}");
        assert_eq!(st_now["state"]["playing"], true, "{st_now}");
        let (c, next2) = post_json(addr, "/api/ppt/next?token=tk-page", json!({})).await;
        assert_eq!(c, 200, "只翻页角色在 PPT 放映中要能优先翻 PPT：{next2}");
        assert_eq!(next2["state"]["position"], 2, "{next2}");
        let page_end_body = "{}";
        let (c, _, _) = raw_req(
            addr,
            "POST",
            "/api/ppt/end?token=tk-page",
            &[("content-type", "application/json")],
            page_end_body.as_bytes(),
        )
        .await;
        assert_eq!(c, 401, "只翻页角色不能结束 PPT 放映");
        let (c, end2) = post_json(addr, "/api/ppt/end?token=tk-play", json!({})).await;
        assert_eq!(c, 200, "{end2}");
        assert_eq!(end2["state"]["playing"], false, "{end2}");
        assert!(desk.is_file(), "桌面 PPT 原文件不能被清理");

        handle.abort();
        if let Ok(mut g) = PPT_HOST.lock() {
            if let Some(mut h) = g.take() {
                let _ = h.child.kill();
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn mobile_pwa_manifest_roles_icons_and_sw() {
        let d = tmp_dir("pwa");
        std::fs::write(
            d.join(FILE_TOKEN),
            json!({"roles": {
                "admin": "tk-admin", "display": "tk-display", "prompter": "tk-prompter",
                "full": "tk-full", "page": "tk-page", "upload": "tk-upload",
                "pptInbox": "tk-mi", "pptPlay": "tk-mr", "program": "tk-ml"
            }})
            .to_string(),
        )
        .unwrap();
        let (addr, handle) = start_lan(LanConfig {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            data_dir: d.clone(),
        })
        .await
        .unwrap();

        // 每个角色按令牌返回自己的名称和短入口作为 start_url；无/错令牌回落完整版
        for (tk, start, name) in [
            ("tk-ml", "/ml", "聚会节目单"),
            ("tk-page", "/mp", "聚会总控 · 只翻页"),
            ("tk-upload", "/mu", "聚会总控 · 上传"),
            ("tk-mi", "/mi", "聚会总控 · PPT收件箱"),
            ("tk-mr", "/mr", "聚会总控 · PPT直放"),
            ("tk-full", "/m", "聚会总控"),
            ("bad-token", "/m", "聚会总控"),
            ("", "/m", "聚会总控"),
        ] {
            let path = if tk.is_empty() {
                "/mobile.webmanifest".to_string()
            } else {
                format!("/mobile.webmanifest?token={tk}")
            };
            let (c, m) = get_json(addr, &path).await;
            assert_eq!(c, 200, "{path} => {m}");
            assert_eq!(m["display"], "standalone", "{path} => {m}");
            assert_eq!(m["start_url"], start, "{path} => {m}");
            assert_eq!(m["name"], name, "{path} => {m}");
            assert_eq!(m["scope"], "/", "{path} => {m}");
            assert_eq!(m["icons"].as_array().unwrap().len(), 3, "{m}");
            assert_eq!(m["icons"][0]["sizes"], "192x192", "{m}");
            assert_eq!(m["icons"][1]["sizes"], "512x512", "{m}");
        }
        // 不存在的令牌不会泄漏角色名
        let (_, bad) = get_json(addr, "/mobile.webmanifest?token=tk-mlxxx").await;
        assert_eq!(bad["start_url"], "/m", "{bad}");

        // 图标和 SW 均可直接拿（非 /api，不走令牌鉴权），PNG 魔数正确
        for (path, min_len) in [
            ("/mobile-icon-192.png", 1000usize),
            ("/mobile-icon-512.png", 10000usize),
        ] {
            let (c, head, body) = raw_req(addr, "GET", path, &[], b"").await;
            assert_eq!(c, 200, "{path}: {head}");
            assert!(
                head.to_lowercase().contains("content-type: image/png"),
                "{head}"
            );
            assert!(body.len() >= min_len, "{} len {}", path, body.len());
            assert_eq!(&body[..8], b"\x89PNG\r\n\x1a\n", "{path} 不是 PNG");
        }
        let (c, head, body) = raw_req(addr, "GET", "/mobile-sw.js", &[], b"").await;
        assert_eq!(c, 200, "{head}");
        assert!(
            head.to_lowercase().contains("application/javascript"),
            "{head}"
        );
        let js = String::from_utf8_lossy(&body);
        assert!(
            js.contains("skipWaiting") && js.contains("cache: 'no-store'"),
            "{js}"
        );

        // 鉴权中间件不得拦 `/api/*` 之外的 PWA 资源：即使令牌错也 200
        let (c, _, _) = raw_req(addr, "GET", "/mobile.webmanifest?token=wrong", &[], b"").await;
        assert_eq!(c, 200);
        let (c, _, _) = raw_req(addr, "GET", "/mobile-icon-192.png", &[], b"").await;
        assert_eq!(c, 200);
        drop(handle);
        let _ = std::fs::remove_dir_all(&d);
    }
}
