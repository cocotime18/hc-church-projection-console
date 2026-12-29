//! `hc-core-svc`（hc-core.exe）：把 `AppCore` 装进服务进程（docs/01 P4-2、docs/03 §1.5/§4）。
//!
//! 流程：加载 Paths → Store::open → AppCore::new → `IpcServer::bind(token)` 绑 127.0.0.1:0 →
//! stdout 打一行 `READY <port>` → 受理客户端：`req{cmd,args}` → `Cmd` → `AppCore::dispatch` →
//! `resp` + 向全部客户端 `broadcast(Event)`。`state` 命令返回全量快照摘要。
#![forbid(unsafe_code)]

use hc_base::paths::Paths;
use hc_core::{AppCore, Cmd, Event};
use hc_ipc::{codes, Event as IpcEvent, IpcError, IpcServer};
use hc_model::page::{build_pages, page_content};
use hc_model::{Plan, PlanItem, Section, Style, Template};
use hc_store::Store;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn arg_value(flag: &str) -> Option<String> {
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == flag {
            return it.next();
        }
    }
    None
}

/// 未指定 --token 时生成随机 token（时间纳秒 + pid，十六进制）。
fn gen_token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:032x}{:08x}", std::process::id())
}

fn arg_str(args: &Value, key: &str) -> Result<String, IpcError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| IpcError::new(codes::E_INVALID, format!("缺少参数 {key}")))
}

/// `style.set/reset/get` 的 `target` 参数：`body`（默认）/ `title`（也接受 `titleStyle`）。
fn style_target_arg(args: &Value) -> Result<hc_core::StyleTarget, IpcError> {
    match args.get("target").and_then(Value::as_str).unwrap_or("body") {
        "title" | "titleStyle" => Ok(hc_core::StyleTarget::Title),
        "body" | "" => Ok(hc_core::StyleTarget::Body),
        other => Err(IpcError::new(
            codes::E_INVALID,
            format!("未知 target: {other}（应为 body / title）"),
        )),
    }
}

/// 字符串数组参数（如 `session.del {ids:[...]}`）：缺参 → E_INVALID；也接受单个 `id`。
fn arg_ids(args: &Value, key: &str) -> Result<Vec<String>, IpcError> {
    if let Some(arr) = args.get(key).and_then(Value::as_array) {
        let mut out = Vec::with_capacity(arr.len());
        for v in arr {
            let s = v.as_str().ok_or_else(|| {
                IpcError::new(codes::E_INVALID, format!("参数 {key} 应为字符串数组"))
            })?;
            out.push(s.to_string());
        }
        if out.is_empty() {
            return Err(IpcError::new(
                codes::E_INVALID,
                format!("参数 {key} 不能为空"),
            ));
        }
        return Ok(out);
    }
    if let Some(s) = args.get("id").and_then(Value::as_str) {
        return Ok(vec![s.to_string()]);
    }
    Err(IpcError::new(codes::E_INVALID, format!("缺少参数 {key}")))
}

fn arg_usize(args: &Value, key: &str) -> Result<usize, IpcError> {
    args.get(key)
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .ok_or_else(|| IpcError::new(codes::E_INVALID, format!("缺少参数 {key}")))
}

fn arg_opt_usize(args: &Value, key: &str) -> Option<usize> {
    args.get(key).and_then(Value::as_u64).map(|n| n as usize)
}

/// 下标数组参数（节目单多选：删除/复制/剪切）。
fn arg_usizes(args: &Value, key: &str) -> Result<Vec<usize>, IpcError> {
    let arr = args
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| IpcError::new(codes::E_INVALID, format!("缺少参数 {key}")))?;
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        out.push(
            v.as_u64().ok_or_else(|| {
                IpcError::new(codes::E_INVALID, format!("参数 {key} 应为整数数组"))
            })? as usize,
        );
    }
    if out.is_empty() {
        return Err(IpcError::new(
            codes::E_INVALID,
            format!("参数 {key} 不能为空"),
        ));
    }
    Ok(out)
}

fn arg_sections(args: &Value, key: &str) -> Result<Vec<Section>, IpcError> {
    let v = args.get(key).cloned().unwrap_or_else(|| json!([]));
    serde_json::from_value(v).map_err(|e| IpcError::new(codes::E_INVALID, format!("{key}: {e}")))
}

fn opt_text(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// P0-5：把选中的封面图片居中裁成 16:9，缩到 800×450，编码 JPEG(quality 85)（与 6.3 imageFileToCoverB64 同尺寸）。
fn cover_jpeg_from_path(path: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    let img = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()?
        .to_rgb8();
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        anyhow::bail!("图片尺寸为空");
    }
    // 中心裁 16:9
    let (cw, ch) = if u64::from(w) * 9 > u64::from(h) * 16 {
        let cw = ((u64::from(h) * 16) / 9).max(1) as u32;
        (cw.min(w), h)
    } else {
        let ch = ((u64::from(w) * 9) / 16).max(1) as u32;
        (w, ch.min(h))
    };
    let x = (w - cw) / 2;
    let y = (h - ch) / 2;
    let cropped = image::imageops::crop_imm(&img, x, y, cw, ch).to_image();
    let small =
        image::imageops::resize(&cropped, 800, 450, image::imageops::FilterType::CatmullRom);
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    enc.encode_image(&image::DynamicImage::ImageRgb8(small))?;
    Ok(out)
}

// ======================= T01：素材扫描 / 缩略图后台任务 =======================
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

static MATERIALS: OnceLock<Mutex<MaterialsTask>> = OnceLock::new();
static PROJ_VIDEO_ACTIVE: AtomicBool = AtomicBool::new(false);
static PROJ_ACTIVITY_MS: AtomicU64 = AtomicU64::new(0);
static PROJ_SIG: OnceLock<Mutex<String>> = OnceLock::new();
static LAST_BCAST_MS: AtomicU64 = AtomicU64::new(0);

const PROJ_ACTIVITY_HOLD_MS: u64 = 1500;
const THUMB_JOB_TIMEOUT_MS: u64 = 12_000;
const THUMB_FAIL_COOLDOWN_MS: u64 = 24 * 3600 * 1000;

fn t01_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn proj_busy_now() -> bool {
    if PROJ_VIDEO_ACTIVE.load(Ordering::Relaxed) {
        return true;
    }
    let last = PROJ_ACTIVITY_MS.load(Ordering::Relaxed);
    last > 0 && t01_now_ms().saturating_sub(last) < PROJ_ACTIVITY_HOLD_MS
}

#[derive(Clone)]
struct ThumbJob {
    id: String,
    kind: String, // "video" | "image"
    path: String,
    force: bool,
    old_cover: String,
    old_thumb_src: String,
    old_thumb_fail_at: u64,
}

struct MaterialsTask {
    phase: &'static str, // "idle" | "scan" | "commit" | "thumbs"
    job: u64,
    scanned: u64,
    accepted: u64,
    kept: u64,
    duplicates: u64,
    removed: u64,
    hashed: u64,
    hash_total: u64,
    thumb_total: u64,
    thumb_done: u64,
    thumb_failed: u64,
    started_at: u64,
    updated_at: u64,
    finished_at: u64,
    last_error: Option<String>,
    last_result: Option<Value>,
    recent: Vec<Value>,
    hi_queue: VecDeque<ThumbJob>,
    lo_queue: VecDeque<ThumbJob>,
    queued_ids: HashSet<String>,
    running_jobs: u32,
    active_workers: u32,
}

impl MaterialsTask {
    fn new() -> Self {
        MaterialsTask {
            phase: "idle",
            job: 0,
            scanned: 0,
            accepted: 0,
            kept: 0,
            duplicates: 0,
            removed: 0,
            hashed: 0,
            hash_total: 0,
            thumb_total: 0,
            thumb_done: 0,
            thumb_failed: 0,
            started_at: 0,
            updated_at: 0,
            finished_at: 0,
            last_error: None,
            last_result: None,
            recent: Vec::new(),
            hi_queue: VecDeque::new(),
            lo_queue: VecDeque::new(),
            queued_ids: HashSet::new(),
            running_jobs: 0,
            active_workers: 0,
        }
    }
    fn reset_for_scan(&mut self, job: u64, now: u64) {
        self.phase = "scan";
        self.job = job;
        self.scanned = 0;
        self.accepted = 0;
        self.kept = 0;
        self.duplicates = 0;
        self.removed = 0;
        self.hashed = 0;
        self.hash_total = 0;
        self.thumb_total = 0;
        self.thumb_done = 0;
        self.thumb_failed = 0;
        self.started_at = now;
        self.updated_at = now;
        self.finished_at = 0;
        self.last_error = None;
        self.recent.clear();
    }
    fn reset_for_thumbs(&mut self, job: u64, now: u64) {
        self.phase = "thumbs";
        self.job = job;
        self.thumb_total = 0;
        self.thumb_done = 0;
        self.thumb_failed = 0;
        self.started_at = now;
        self.updated_at = now;
        self.finished_at = 0;
        self.last_error = None;
        self.recent.clear();
        self.hi_queue.clear();
        self.lo_queue.clear();
        self.queued_ids.clear();
        self.running_jobs = 0;
        self.active_workers = 0;
    }
    fn status_value(&self) -> Value {
        json!({
            "phase": self.phase,
            "job": self.job,
            "scanned": self.scanned,
            "accepted": self.accepted,
            "kept": self.kept,
            "duplicates": self.duplicates,
            "removed": self.removed,
            "hashed": self.hashed,
            "hashTotal": self.hash_total,
            "thumbTotal": self.thumb_total,
            "thumbDone": self.thumb_done,
            "thumbFailed": self.thumb_failed,
            "queuedHi": self.hi_queue.len(),
            "queuedLo": self.lo_queue.len(),
            "startedAt": self.started_at,
            "updatedAt": self.updated_at,
            "finishedAt": self.finished_at,
            "lastError": self.last_error,
            "lastResult": self.last_result,
            "recent": self.recent,
        })
    }
    fn push_recent(&mut self, v: Value) {
        self.recent.push(v);
        if self.recent.len() > 60 {
            let drop_n = self.recent.len() - 60;
            self.recent.drain(0..drop_n);
        }
    }
}

fn materials_snapshot_status() -> Value {
    let m = MATERIALS
        .get_or_init(|| Mutex::new(MaterialsTask::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m.status_value()
}

thread_local! {
    /// P2-2：当前 worker 线程的 IPC server（spawn_blocking 里处理 import/export 时用于推送进度事件）
    static TRANSFER_SRV: std::cell::RefCell<Option<Arc<IpcServer>>> = const { std::cell::RefCell::new(None) };
}

fn transfer_progress_event(dir: &str, pct: u8, msg: &str) -> IpcEvent {
    IpcEvent::new(
        "TransferProgress",
        json!({"dir": dir, "pct": pct.min(100), "msg": msg}),
    )
}

fn emit_transfer(dir: &str, pct: u8, msg: &str) {
    let srv = TRANSFER_SRV.with(|c| c.borrow().clone());
    if let Some(srv) = srv {
        srv.broadcast(&transfer_progress_event(dir, pct, msg));
    }
}

fn bcast_materials(srv: &Arc<IpcServer>, force: bool) {
    let now = t01_now_ms();
    if !force {
        let last = LAST_BCAST_MS.load(Ordering::Relaxed);
        if now.saturating_sub(last) < 300 {
            return;
        }
    }
    LAST_BCAST_MS.store(now, Ordering::Relaxed);
    let st = materials_snapshot_status();
    srv.broadcast(&IpcEvent::new("MaterialsStatus", st));
}

fn with_task<F: FnOnce(&mut MaterialsTask)>(f: F) {
    let mut m = MATERIALS
        .get_or_init(|| Mutex::new(MaterialsTask::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    f(&mut m);
}

/// T01 子进程模式：`hc-core-svc --thumb-one <video|image> <src> <out_tmp> <max_w>`。
/// 不初始化日志/看门狗/端口，成功 exit 0，失败退出码 3(参数)/4(打开失败)/5(生成失败)。
fn run_thumb_one_mode(args: &[String]) -> i32 {
    let Some(pos) = args.iter().position(|a| a == "--thumb-one") else {
        return 0;
    };
    let rest = &args[pos + 1..];
    if rest.len() < 4 {
        return 3;
    }
    let kind = rest[0].as_str();
    let src = std::path::Path::new(&rest[1]);
    let out = std::path::Path::new(&rest[2]);
    let max_w: u32 = rest[3].parse().unwrap_or(480).clamp(64, 1280);
    if !src.exists() {
        return 4;
    }
    let r = if kind == "video" {
        hc_media::save_thumbnail_v2(src, out, max_w)
    } else {
        hc_media::save_image_thumbnail(src, out, max_w)
    };
    match r {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("[thumb-one] {}", e);
            5
        }
    }
}

fn materials_scan_cmd(
    core: Arc<Mutex<AppCore>>,
    srv: Arc<IpcServer>,
    args: Value,
) -> Result<(Value, Vec<IpcEvent>), IpcError> {
    let now = t01_now_ms();
    let (started, job, status) = {
        let mut m = MATERIALS
            .get_or_init(|| Mutex::new(MaterialsTask::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if m.phase != "idle" {
            (false, m.job, m.status_value())
        } else {
            let job = m.job + 1;
            m.reset_for_scan(job, now);
            (true, job, m.status_value())
        }
    };
    if !started {
        return Ok((
            json!({"ok": true, "started": false, "busy": true, "job": job, "status": status}),
            vec![],
        ));
    }
    bcast_materials(&srv, true);
    let srv_w = srv.clone();
    let res = std::thread::Builder::new()
        .name("materials-scan".into())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                materials_scan_worker(core, srv_w.clone(), args)
            }));
            if outcome.is_err() {
                with_task(|m| {
                    m.phase = "idle";
                    m.updated_at = t01_now_ms();
                    m.finished_at = m.updated_at;
                    m.last_error = Some("扫描线程异常退出".into());
                });
                bcast_materials(&srv_w, true);
            }
        });
    if let Err(e) = res {
        with_task(|m| {
            m.phase = "idle";
            m.updated_at = t01_now_ms();
            m.finished_at = m.updated_at;
            m.last_error = Some(format!("启动扫描线程失败: {e}"));
        });
        bcast_materials(&srv, true);
        return Err(IpcError::new(
            codes::E_INTERNAL,
            format!("启动扫描线程失败: {e}"),
        ));
    }
    Ok((json!({"ok": true, "started": true, "job": job}), vec![]))
}

fn materials_scan_worker(core: Arc<Mutex<AppCore>>, srv: Arc<IpcServer>, args: Value) {
    // 1) 短锁取输入快照
    let bundle_r = {
        let c = core.lock().unwrap_or_else(|e| e.into_inner());
        c.materials_scan_bundle(&args)
    };
    let bundle = match bundle_r {
        Ok(b) => b,
        Err(e) => {
            with_task(|m| {
                m.phase = "idle";
                m.updated_at = t01_now_ms();
                m.finished_at = m.updated_at;
                m.last_error = Some(format!("读取素材清单失败: {e}"));
            });
            bcast_materials(&srv, true);
            return;
        }
    };
    let now_iso = hc_base::time::now_iso();
    let existing: hc_model::MaterialFile = match serde_json::from_value(
        bundle.get("existing").cloned().unwrap_or_else(|| json!({})),
    ) {
        Ok(x) => x,
        Err(e) => {
            with_task(|m| {
                m.phase = "idle";
                m.updated_at = t01_now_ms();
                m.finished_at = m.updated_at;
                m.last_error = Some(format!("解析现有素材索引失败: {e}"));
            });
            bcast_materials(&srv, true);
            return;
        }
    };
    let roots = bundle.get("roots").cloned().unwrap_or_else(|| json!([]));
    let policy = bundle.get("policy").cloned().unwrap_or_else(|| json!({}));
    let machine = bundle
        .get("machine")
        .and_then(Value::as_str)
        .unwrap_or("本机")
        .to_string();
    let user_order: Vec<String> = bundle
        .get("user_order")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut cb = |p: &hc_library::materials::ScanProgress| {
        with_task(|m| {
            m.scanned = p.scanned;
            m.accepted = p.accepted;
            m.hashed = p.hashed;
            m.hash_total = p.hash_total;
            m.updated_at = t01_now_ms();
        });
        bcast_materials(&srv, false);
    };
    let mut io = || {
        // 哈希大文件时避开前台投影/切歌：投影活跃期每读 4MiB 节流 25ms
        if proj_busy_now() {
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    let hooks = hc_library::materials::ScanHooks {
        user_order: &user_order,
        on_progress: Some(&mut cb),
        on_io_slice: Some(&mut io),
    };
    let mf = hc_library::materials::scan_with_options(
        &existing, &roots, &policy, &machine, &now_iso, hooks,
    );

    // 2) 提交阶段
    with_task(|m| {
        m.phase = "commit";
        m.updated_at = t01_now_ms();
    });
    bcast_materials(&srv, true);
    let commit_r = {
        let c = core.lock().unwrap_or_else(|e| e.into_inner());
        let v = match serde_json::to_value(&mf) {
            Ok(v) => v,
            Err(e) => {
                with_task(|m| {
                    m.phase = "idle";
                    m.updated_at = t01_now_ms();
                    m.finished_at = m.updated_at;
                    m.last_error = Some(format!("序列化扫描结果失败: {e}"));
                });
                bcast_materials(&srv, true);
                return;
            }
        };
        c.materials_scan_commit(v)
    };
    match commit_r {
        Ok(saved) => {
            let st = saved.get("stats").cloned().unwrap_or_else(|| json!({}));
            let kept = saved
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.len() as u64)
                .or_else(|| st.get("kept").and_then(Value::as_u64))
                .unwrap_or(0);
            let scanned = st.get("scanned").and_then(Value::as_u64).unwrap_or(0);
            let duplicates = st.get("duplicates").and_then(Value::as_u64).unwrap_or(0);
            let removed = st.get("removed").and_then(Value::as_u64).unwrap_or(0);
            let accepted = st
                .get("accepted")
                .and_then(Value::as_u64)
                .unwrap_or(scanned);
            with_task(|m| {
                m.phase = "idle";
                m.scanned = scanned;
                m.accepted = accepted;
                m.kept = kept;
                m.duplicates = duplicates;
                m.removed = removed;
                m.updated_at = t01_now_ms();
                m.finished_at = m.updated_at;
                m.last_error = None;
                m.last_result = Some(json!({
                    "scanned": scanned,
                    "accepted": accepted,
                    "kept": kept,
                    "duplicates": duplicates,
                    "removed": removed,
                }));
            });
            bcast_materials(&srv, true);
        }
        Err(e) => {
            with_task(|m| {
                m.phase = "idle";
                m.updated_at = t01_now_ms();
                m.finished_at = m.updated_at;
                m.last_error = Some(format!("提交素材扫描失败: {e}"));
            });
            bcast_materials(&srv, true);
        }
    }
}

fn materials_item_to_job(it: &Value, force: bool) -> Option<ThumbJob> {
    let id = it
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let path = it
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if id.is_empty() || path.is_empty() {
        return None;
    }
    let k = it.get("kind").and_then(Value::as_str).unwrap_or("");
    let kind = if k == hc_library::materials::KIND_VIDEO {
        "video"
    } else if k == hc_library::materials::KIND_IMAGE {
        "image"
    } else {
        return None;
    };
    Some(ThumbJob {
        id,
        kind: kind.to_string(),
        path,
        force,
        old_cover: it
            .get("cover")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        old_thumb_src: it
            .get("thumbSrc")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        old_thumb_fail_at: it.get("thumbFailAt").and_then(Value::as_u64).unwrap_or(0),
    })
}

fn materials_ensure_cmd(
    core: Arc<Mutex<AppCore>>,
    srv: Arc<IpcServer>,
    args: Value,
) -> Result<(Value, Vec<IpcEvent>), IpcError> {
    let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
    let scope = args.get("scope").and_then(Value::as_str).unwrap_or("");
    let ids: Vec<String> = args
        .get("ids")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let want_all =
        scope == "all" || (ids.is_empty() && scope.is_empty() && args.get("ids").is_none());

    // 短锁读取素材清单（不写盘、不做扫描）
    let (data_root, items) = {
        let c = core.lock().unwrap_or_else(|e| e.into_inner());
        let dr = c.store().data_root().to_path_buf();
        let cat = c
            .materials_catalog()
            .unwrap_or_else(|_| json!({"items": []}));
        let items = cat
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        (dr, items)
    };
    if !want_all && ids.is_empty() {
        return Ok((
            json!({"ok": true, "queued": 0, "status": materials_snapshot_status()}),
            vec![],
        ));
    }
    let now = t01_now_ms();
    let mut new_jobs: Vec<ThumbJob> = Vec::new();
    if want_all {
        for it in &items {
            if let Some(j) = materials_item_to_job(it, force) {
                if !force
                    && j.old_thumb_fail_at > 0
                    && now.saturating_sub(j.old_thumb_fail_at) < THUMB_FAIL_COOLDOWN_MS
                {
                    continue;
                }
                new_jobs.push(j);
            }
        }
    } else {
        for id in &ids {
            let Some(it) = items
                .iter()
                .find(|it| it.get("id").and_then(Value::as_str) == Some(id.as_str()))
            else {
                continue;
            };
            if let Some(j) = materials_item_to_job(it, force) {
                if !force
                    && j.old_thumb_fail_at > 0
                    && now.saturating_sub(j.old_thumb_fail_at) < THUMB_FAIL_COOLDOWN_MS
                {
                    continue;
                }
                new_jobs.push(j);
            }
        }
    }
    if new_jobs.is_empty() {
        return Ok((
            json!({"ok": true, "queued": 0, "status": materials_snapshot_status()}),
            vec![],
        ));
    }
    let mut start_workers = false;
    let mut queued = 0usize;
    let status = {
        let mut m = MATERIALS
            .get_or_init(|| Mutex::new(MaterialsTask::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if m.phase == "scan" || m.phase == "commit" {
            return Ok((
                json!({"ok": true, "queued": 0, "deferred": true, "status": m.status_value()}),
                vec![],
            ));
        }
        if m.phase == "idle" {
            let job = m.job + 1;
            m.reset_for_thumbs(job, now);
        }
        for j in new_jobs {
            if m.queued_ids.contains(&j.id) {
                continue;
            }
            m.queued_ids.insert(j.id.clone());
            m.thumb_total += 1;
            if want_all {
                m.lo_queue.push_back(j);
            } else {
                m.hi_queue.push_back(j);
            }
            queued += 1;
        }
        if m.phase == "thumbs" && m.active_workers == 0 {
            m.active_workers = 2;
            start_workers = true;
        }
        m.updated_at = now;
        m.status_value()
    };
    if queued > 0 {
        if start_workers {
            spawn_thumb_workers(core, srv.clone(), data_root);
        }
        bcast_materials(&srv, true);
    }
    Ok((
        json!({"ok": true, "queued": queued, "status": status}),
        vec![],
    ))
}

fn clean_abs_fwd(p: &std::path::Path) -> String {
    let c = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = c.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.replace('\\', "/")
}

fn spawn_thumb_workers(core: Arc<Mutex<AppCore>>, srv: Arc<IpcServer>, data_root: PathBuf) {
    // 关键：dataRoot 可能配成 `../data` 这类非规范路径；Tauri asset scope 拒绝带 `..` 的 URL，
    // 落盘 cover 必须用 canonicalize 后的干净绝对路径（去 `\\?\` 前缀、统一 `/`）。
    let data_canon = std::fs::canonicalize(&data_root).unwrap_or(data_root);
    let thumbs_dir = data_canon.join("thumbs");
    let _ = std::fs::create_dir_all(&thumbs_dir);
    let data_root_fwd = clean_abs_fwd(&data_canon);
    for idx in 0..2u32 {
        let core = core.clone();
        let srv = srv.clone();
        let thumbs_dir = thumbs_dir.clone();
        let data_root_fwd = data_root_fwd.clone();
        let _ = std::thread::Builder::new()
            .name(format!("materials-thumb-{idx}"))
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    thumb_worker_loop(idx, core, srv.clone(), thumbs_dir, data_root_fwd)
                }));
                if outcome.is_err() {
                    with_task(|m| {
                        if m.active_workers > 0 {
                            m.active_workers -= 1;
                        }
                        if m.active_workers == 0 {
                            m.phase = "idle";
                            m.running_jobs = 0;
                            m.hi_queue.clear();
                            m.lo_queue.clear();
                            m.queued_ids.clear();
                            m.updated_at = t01_now_ms();
                            m.finished_at = m.updated_at;
                            m.last_error = Some("缩略图线程异常退出".into());
                        }
                    });
                    bcast_materials(&srv, true);
                }
            });
    }
}

fn flush_thumb_updates(core: &Arc<Mutex<AppCore>>, pending: &mut Vec<Value>) {
    if pending.is_empty() {
        return;
    }
    let payload = json!({"updates": std::mem::take(pending)});
    let c = core.lock().unwrap_or_else(|e| e.into_inner());
    let _ = c.materials_apply_thumbs(&payload);
}

fn thumb_worker_loop(
    idx: u32,
    core: Arc<Mutex<AppCore>>,
    srv: Arc<IpcServer>,
    thumbs_dir: PathBuf,
    data_root_fwd: String,
) {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("hc-core-svc.exe"));
    let mut pending_updates: Vec<Value> = Vec::new();
    let mut last_flush = t01_now_ms();
    loop {
        // 取任务（30–60ms 轮询即可；空转只睡线程，不占 CPU）
        let picked: Option<(ThumbJob, bool)> = {
            let mut m = MATERIALS
                .get_or_init(|| Mutex::new(MaterialsTask::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if m.phase != "thumbs" {
                // 被外部复位（异常兜底）：线程退出
                if m.active_workers > 0 {
                    m.active_workers -= 1;
                }
                None
            } else {
                let busy = proj_busy_now();
                if busy && idx >= 1 {
                    // 投影活跃：降为 1 路并发
                    if m.hi_queue.is_empty() && m.lo_queue.is_empty() && m.running_jobs == 0 {
                        m.active_workers -= 1;
                        if m.active_workers == 0 {
                            m.phase = "idle";
                            m.updated_at = t01_now_ms();
                            m.finished_at = m.updated_at;
                        }
                        None
                    } else {
                        drop(m);
                        std::thread::sleep(Duration::from_millis(150));
                        continue;
                    }
                } else if let Some(j) = m.hi_queue.pop_front() {
                    m.running_jobs += 1;
                    Some((j, true))
                } else if !busy {
                    if let Some(j) = m.lo_queue.pop_front() {
                        m.running_jobs += 1;
                        Some((j, false))
                    } else {
                        if m.running_jobs == 0 {
                            m.active_workers -= 1;
                            if m.active_workers == 0 {
                                m.phase = "idle";
                                m.updated_at = t01_now_ms();
                                m.finished_at = m.updated_at;
                                m.last_error = None;
                            }
                            None
                        } else {
                            // 等另一个线程跑完再判断
                            drop(m);
                            std::thread::sleep(Duration::from_millis(40));
                            continue;
                        }
                    }
                } else {
                    // busy 且 idx==0：只取 hi_queue；若没有则等（低优先暂停）
                    if m.running_jobs == 0 && m.hi_queue.is_empty() && m.lo_queue.is_empty() {
                        m.active_workers -= 1;
                        if m.active_workers == 0 {
                            m.phase = "idle";
                            m.updated_at = t01_now_ms();
                            m.finished_at = m.updated_at;
                        }
                        None
                    } else {
                        drop(m);
                        std::thread::sleep(Duration::from_millis(150));
                        continue;
                    }
                }
            }
        };
        let Some((job, _is_hi)) = picked else {
            // 线程退出前必须把未满 20 条/未到 1.5s 的 patch 落盘，否则最后几张封面丢失
            flush_thumb_updates(&core, &mut pending_updates);
            return;
        };
        // 处理单任务
        let ok = process_thumb_job(
            &exe,
            &job,
            &thumbs_dir,
            &data_root_fwd,
            &mut pending_updates,
        );
        if pending_updates.len() >= 20 || t01_now_ms().saturating_sub(last_flush) >= 1500 {
            flush_thumb_updates(&core, &mut pending_updates);
            last_flush = t01_now_ms();
        }
        // 更新任务状态；若队列已空，先落盘本线程未提交的 patch（防 idle finalize 后还有尾巴没写进 materials.json）
        let need_flush_tail = {
            let m = MATERIALS
                .get_or_init(|| Mutex::new(MaterialsTask::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            m.hi_queue.is_empty() && m.lo_queue.is_empty() && !pending_updates.is_empty()
        };
        if need_flush_tail {
            flush_thumb_updates(&core, &mut pending_updates);
            last_flush = t01_now_ms();
        }
        let now = t01_now_ms();
        let mut finish = false;
        {
            let mut m = MATERIALS
                .get_or_init(|| Mutex::new(MaterialsTask::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if m.running_jobs > 0 {
                m.running_jobs -= 1;
            }
            if ok {
                m.thumb_done += 1;
            } else {
                m.thumb_failed += 1;
            }
            m.queued_ids.remove(&job.id);
            m.updated_at = now;
            if m.phase != "thumbs" {
                finish = true;
            }
        }
        bcast_materials(&srv, false);
        if finish {
            flush_thumb_updates(&core, &mut pending_updates);
            return;
        }
        // 任务间小间隔，给前台投影/切歌让出 CPU/磁盘/解码器
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// 执行单个缩略图任务：校验源/旧图 → 需要则起 `--thumb-one` 子进程 → 成功原子替换并返回更新 patch。
fn process_thumb_job(
    exe: &std::path::Path,
    job: &ThumbJob,
    thumbs_dir: &std::path::Path,
    data_root_fwd: &str,
    pending_updates: &mut Vec<Value>,
) -> bool {
    let now = t01_now_ms();
    let src = std::path::Path::new(&job.path);
    let meta = match std::fs::metadata(src) {
        Ok(m) if m.len() > 0 => m,
        _ => {
            pending_updates.push(json!({
                "id": job.id,
                "cover": "",
                "thumbAt": 0,
                "thumbSrc": "",
                "thumbFailAt": now,
            }));
            with_task(|m| {
                m.push_recent(json!({"id": job.id, "ok": false, "error": "源文件不存在或为空"}));
            });
            return false;
        }
    };
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let stamp = format!("{}|{}", meta.len(), mtime_ms);
    let cover_path = thumbs_dir.join(format!("{}.jpg", job.id));
    let cover_str = format!("{}/thumbs/{}.jpg", data_root_fwd, job.id);
    let cover_mtime = std::fs::metadata(&cover_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let cover_ok = hc_media::thumb_is_usable(&cover_path);
    let need = job.force || !cover_ok || job.old_cover != cover_str || job.old_thumb_src != stamp;
    if !need {
        // 旧图可用且源未变：只补齐 cover/thumbAt/thumbSrc 归一化字段
        if job.old_cover != cover_str || job.old_thumb_src != stamp || cover_mtime > 0 {
            pending_updates.push(json!({
                "id": job.id,
                "cover": cover_str,
                "thumbAt": cover_mtime.max(1),
                "thumbSrc": stamp,
            }));
        }
        with_task(|m| {
            m.push_recent(json!({"id": job.id, "ok": true, "cover": cover_str, "reused": true}));
        });
        return true;
    }

    let tmp = thumbs_dir.join(format!(
        ".{}.jpg.tmp-{}-{}",
        job.id,
        std::process::id(),
        now
    ));
    let _ = std::fs::remove_file(&tmp);
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--thumb-one")
        .arg(&job.kind)
        .arg(&job.path)
        .arg(&tmp)
        .arg("480")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    for k in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        cmd.env_remove(k);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            let _ = std::fs::remove_file(&tmp);
            pending_updates.push(json!({
                "id": job.id,
                "cover": "",
                "thumbAt": 0,
                "thumbSrc": "",
                "thumbFailAt": now,
            }));
            with_task(|m| {
                m.push_recent(json!({"id": job.id, "ok": false, "error": "启动抓帧子进程失败"}));
            });
            return false;
        }
    };
    let started = t01_now_ms();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if t01_now_ms().saturating_sub(started) >= THUMB_JOB_TIMEOUT_MS {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(_) => {
                let _ = child.kill();
                break None;
            }
        }
    };
    let success = matches!(status, Some(st) if st.success()) && tmp.exists();
    if success {
        // Windows：rename 覆盖已存在目标可能失败，先删旧图（先写 tmp 已确保完整）
        let _ = std::fs::remove_file(&cover_path);
        match std::fs::rename(&tmp, &cover_path) {
            Ok(_) => {
                let ts = t01_now_ms();
                pending_updates.push(json!({
                    "id": job.id,
                    "cover": cover_str,
                    "thumbAt": ts,
                    "thumbSrc": stamp,
                    "thumbFailAt": 0,
                }));
                with_task(|m| {
                    m.push_recent(json!({"id": job.id, "ok": true, "cover": cover_str}));
                });
                return true;
            }
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
    let err = if timed_out {
        "抓帧超时"
    } else {
        "抓帧失败（黑帧/解码失败）"
    };
    // 失败：旧封面本身可用且源未变（如手动 force 重建中偶发失败）→ 保留旧图只记冷却；
    // 否则清空失效/坏封面并记录 failAt 做 24h 退避。
    let keep_old = cover_ok && job.old_thumb_src == stamp && job.old_cover == cover_str;
    if keep_old {
        pending_updates.push(json!({
            "id": job.id,
            "thumbFailAt": now,
        }));
    } else {
        pending_updates.push(json!({
            "id": job.id,
            "cover": "",
            "thumbAt": 0,
            "thumbSrc": "",
            "thumbFailAt": now,
        }));
    }
    with_task(|m| {
        m.push_recent(json!({"id": job.id, "ok": false, "error": err}));
    });
    false
}

/// P8-1 第二刀：旧版 83 个 API 函数名（`tools/contract-baseline.json` 基线，顺序一致）。
pub const LEGACY_API_NAMES: [&str; 83] = [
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

/// 旧函数名派发（写命令）：与主 dispatch 同套落盘/事件/回包。
fn legacy_dispatch(core: &Mutex<AppCore>, c: Cmd) -> Result<(Value, Vec<IpcEvent>), IpcError> {
    let mut guard = core
        .lock()
        .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
    match guard.dispatch(c) {
        Ok(events) => {
            let _ = guard.write_prompter_state();
            let _ = guard.write_live_state();
            let ipc_events: Vec<IpcEvent> = events.iter().map(event_to_ipc).collect();
            let names: Vec<String> = ipc_events.iter().map(|e| e.name.clone()).collect();
            let result = json!({"ok": true, "events": names, "state": guard.state_summary()});
            Ok((result, ipc_events))
        }
        Err(e) => Err(IpcError::new(codes::E_INVALID, e.to_string())),
    }
}

/// P8-1 第二刀：旧 83 函数名兼容层（`/api/call` 用旧名字直接调）。
/// - 调试类（ui.show/ui.probe/dom.css/dom.js/dom.probe）→ `E_NOT_SUPPORTED`；
/// - 读命令（plan.list/plan.get/plan.revision/notice.get/settings.get）直接读 core；
/// - 写命令翻成现有 `Cmd` 派发（plan.addText/addSong/addBible/rename/del/move、page.goto/next/prev、item.tpl/bg、save.now、songs.add）；
/// - 其余基线里的名字 → `E_NOT_SUPPORTED`「旧 API 函数尚未迁移」（区别于真正的 `E_NOT_FOUND` 未知命令）。
fn legacy_compat(
    core: &Mutex<AppCore>,
    cmd: &str,
    args: &Value,
) -> Option<Result<(Value, Vec<IpcEvent>), IpcError>> {
    let cur_item = || -> usize { core.lock().map(|g| g.cursor().0).unwrap_or(0) };
    let opt_idx = |key: &str| -> Option<usize> {
        args.get(key)
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
            })
            .map(|n| n as usize)
    };
    // P8-1 收尾：把 AppCore 旧 API 方法的 (数据, 事件) 转成 IPC 回包并落状态文件
    let finish = |g: &mut AppCore,
                  res: Result<(Value, Vec<Event>), hc_base::err::HcError>|
     -> Result<(Value, Vec<IpcEvent>), IpcError> {
        match res {
            Ok((v, ev)) => {
                let _ = g.write_prompter_state();
                let _ = g.write_live_state();
                let ipc: Vec<IpcEvent> = ev.iter().map(event_to_ipc).collect();
                Ok((v, ipc))
            }
            Err(e) => Err(IpcError::new(codes::E_INVALID, e.to_string())),
        }
    };
    let r: Result<(Value, Vec<IpcEvent>), IpcError> = match cmd {
        "ui.show" | "ui.probe" | "dom.css" | "dom.js" | "dom.probe" => Err(IpcError::new(
            codes::E_NOT_SUPPORTED,
            format!("调试类函数不迁移：{cmd}"),
        )),
        "plan.list" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let with_style = args
                .get("withStyle")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut out = Vec::new();
            for (i, it) in g.plan().items.iter().enumerate() {
                let mut o = json!({
                    "i": i,
                    "type": it.kind().as_str(),
                    "name": it.name(),
                    "pages": it.page_count(),
                    "tpl": it.get("tpl").and_then(Value::as_str).unwrap_or(""),
                    "bg": it.get("bg").and_then(Value::as_str).unwrap_or(""),
                    "ref": it.get("ref").and_then(Value::as_str).unwrap_or(""),
                    "version": it.get("version").and_then(Value::as_str).unwrap_or(""),
                });
                if with_style {
                    o["body"] = it.get("style").cloned().unwrap_or(Value::Null);
                    o["title"] = it.get("titleStyle").cloned().unwrap_or(Value::Null);
                }
                match it.kind().as_str() {
                    "poem" => {
                        let secs: Vec<Value> = it
                            .sections()
                            .iter()
                            .map(|s| json!({"no": s.no, "label": s.label, "lines": s.lines.len()}))
                            .collect();
                        o["sections"] = Value::Array(secs);
                    }
                    "bible" => o["verses"] = json!(it.verses().len()),
                    "text" => {
                        o["lines"] = json!(it
                            .get("lines")
                            .and_then(Value::as_array)
                            .map(|a| a.len())
                            .unwrap_or(0))
                    }
                    "countdown" => o["secs"] = it.get("secs").cloned().unwrap_or_else(|| json!(0)),
                    _ => {}
                }
                out.push(o);
            }
            Ok((Value::Array(out), Vec::new()))
        })(),
        "plan.snapshot" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            // 手机/LAN 读当前节目单的统一入口：core 在线时给内存里的节目单（含电脑端未保存的改动），
            // 不再让手机按旧盘面 plan.json 编辑/回写，避免把电脑端正在编辑的节目单冲掉。
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let plan = serde_json::to_value(g.plan())
                .map_err(|e| IpcError::new(codes::E_INTERNAL, format!("plan 序列化：{e}")))?;
            Ok((
                json!({
                    "plan": plan,
                    "dirty": g.is_dirty(),
                    "items": g.plan().item_count(),
                }),
                Vec::new(),
            ))
        })(),
        "plan.get" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let i = opt_idx("i")
                .or_else(|| opt_idx("index"))
                .unwrap_or_else(|| g.cursor().0);
            let n = g.plan().item_count();
            let it = g.plan().item(i).ok_or_else(|| {
                IpcError::new(codes::E_NOT_FOUND, format!("第 {i} 项不存在（共 {n} 项）"))
            })?;
            Ok((
                json!({
                    "i": i,
                    "item": serde_json::to_value(it).unwrap_or(Value::Null),
                    "layout": it.get("layout").and_then(Value::as_str).unwrap_or("lines"),
                    "blocks": it.get("blocks").cloned().unwrap_or(Value::Null),
                }),
                Vec::new(),
            ))
        })(),
        "plan.revision" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            Ok((
                json!({
                    "dirty": g.is_dirty(),
                    "items": g.plan().item_count(),
                    "name": g.plan().name.clone(),
                    "file": "data/plan.json",
                }),
                Vec::new(),
            ))
        })(),
        "notice.get" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let txt = g.notice().map(|n| n.text.clone()).unwrap_or_default();
            let on = !txt.is_empty();
            Ok((json!({"notice": txt, "on": on}), Vec::new()))
        })(),
        "settings.get" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            Ok((
                serde_json::to_value(g.settings()).unwrap_or(Value::Null),
                Vec::new(),
            ))
        })(),
        "tags.list" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_tags_list(g.old_use_filter())
                .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
            Ok((v, Vec::new()))
        })(),
        "songs.tree" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_songs_tree()
                .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
            Ok((v, Vec::new()))
        })(),
        "songs.get" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let id = args.get("id").and_then(Value::as_i64);
            let name = args.get("name").and_then(Value::as_str);
            let lib = args.get("lib").and_then(Value::as_str);
            let v = g.old_song_get(id, name, lib).map_err(|e| match e {
                hc_base::err::HcError::NotFound(m) => IpcError::new(codes::E_NOT_FOUND, m),
                other => IpcError::new(codes::E_INVALID, other.to_string()),
            })?;
            Ok((v, Vec::new()))
        })(),
        "session.current" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let cur = g.current_session().map(str::to_string);
            let idx = serde_json::to_value(g.sessions()).unwrap_or(Value::Null);
            let name = cur
                .as_ref()
                .and_then(|id| {
                    idx.get("list").and_then(Value::as_array).and_then(|a| {
                        a.iter()
                            .find(|s| s.get("id").and_then(Value::as_str) == Some(id.as_str()))
                            .and_then(|s| s.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                })
                .unwrap_or_default();
            Ok((
                json!({"id": cur, "name": name, "on": cur.is_some()}),
                Vec::new(),
            ))
        })(),
        "page.state" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let (i, page) = g.cursor();
            let item = g.plan().item(i);
            let pages = item.map(|it| it.page_count()).unwrap_or(0);
            let item_name = item.map(|it| it.name().to_string()).unwrap_or_default();
            let item_type = item
                .map(|it| it.kind().as_str().to_string())
                .unwrap_or_default();
            let pc = hc_model::page::page_content(g.plan(), i, page);
            let lines = pc.as_ref().map(|c| c.lines.clone()).unwrap_or_default();
            Ok((
                json!({
                    "i": i,
                    "page": page,
                    "pages": pages,
                    "name": item_name,
                    "type": item_type,
                    "title": pc.as_ref().and_then(|c| c.title.clone()),
                    "lines": lines,
                    "text": lines.join("\n"),
                    "bg": pc.as_ref().map(|c| c.bg.clone()).unwrap_or_default(),
                    "bgColor": pc.as_ref().and_then(|c| c.bg_color.clone()),
                    "role": pc.as_ref().map(|c| serde_json::to_value(&c.role).unwrap_or(Value::Null)).unwrap_or(Value::Null),
                }),
                Vec::new(),
            ))
        })(),
        "page.list" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let i = opt_idx("i").unwrap_or_else(|| g.cursor().0);
            let item = g.plan().item(i).ok_or_else(|| {
                IpcError::new(
                    codes::E_NOT_FOUND,
                    format!("第 {i} 项不存在（共 {} 项）", g.plan().item_count()),
                )
            })?;
            let built = hc_model::page::build_pages(item);
            let pages: Vec<Value> = built
                .iter()
                .enumerate()
                .map(|(k, p)| {
                    json!({
                        "i": k,
                        "id": p.id,
                        "role": serde_json::to_value(&p.role).unwrap_or(Value::Null),
                        "sectionId": p.section_id,
                    })
                })
                .collect();
            Ok((Value::Array(pages), Vec::new()))
        })(),
        "plan.addText" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let lines: Vec<String> =
                serde_json::from_value(args.get("lines").cloned().unwrap_or_else(|| json!([])))
                    .map_err(|e| IpcError::new(codes::E_INVALID, format!("lines: {e}")))?;
            legacy_dispatch(
                core,
                Cmd::ItemAddText {
                    name: arg_str(args, "name")?,
                    lines,
                },
            )
        })(),
        "plan.addSong" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let name = arg_str(args, "name")?;
            let sections = arg_sections(args, "sections")?;
            if sections.is_empty() {
                return Err(IpcError::new(
                    codes::E_INVALID,
                    "plan.addSong 需要 sections（按歌库名查找后续刀接）",
                ));
            }
            legacy_dispatch(
                core,
                Cmd::ItemAddSong {
                    name,
                    sections,
                    lib: None,
                },
            )
        })(),
        "songs.add" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let name = arg_str(args, "name")?;
            let lib = args.get("lib").and_then(Value::as_str).map(str::to_string);
            let sections = args.get("sections").cloned();
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_songs_add(&name, lib.as_deref(), sections.as_ref())
                .map_err(|e| match e {
                    hc_base::err::HcError::NotFound(m) => IpcError::new(codes::E_NOT_FOUND, m),
                    other => IpcError::new(codes::E_INVALID, other.to_string()),
                })?;
            Ok((v, Vec::new()))
        })(),
        "ocr.addSong" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            // P9-5：OCR 校对后写入——歌库已有同名 → 用歌库版本（不重复建歌）；否则存进「我的歌库」；再插入节目单
            let name = arg_str(args, "name")?;
            let sections_val = args.get("sections").cloned().ok_or_else(|| {
                IpcError::new(codes::E_INVALID, "缺少 sections（校对后的歌词段落）")
            })?;
            let (used_existing, secs_val) = {
                let mut g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                match g.old_song_get(None, Some(&name), None) {
                    Ok(song) => {
                        let secs = song.get("sections").cloned().unwrap_or(Value::Null);
                        (true, secs)
                    }
                    Err(_) => {
                        g.old_songs_add(&name, Some("我的歌库"), Some(&sections_val))
                            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
                        // old_songs_add 只回 {id,name,lib,sections:"段数"}，新歌段落用请求里的原数组
                        (false, sections_val.clone())
                    }
                }
            };
            let sections: Vec<Section> = serde_json::from_value(secs_val)
                .map_err(|e| IpcError::new(codes::E_INVALID, format!("歌词段落格式不对：{e}")))?;
            if sections.is_empty() {
                return Err(IpcError::new(codes::E_INVALID, "歌词段落为空"));
            }
            let (v, ev) = legacy_dispatch(
                core,
                Cmd::ItemAddSong {
                    name: name.clone(),
                    sections,
                    lib: None,
                },
            )?;
            Ok((
                json!({"ok": true, "name": name, "usedExisting": used_existing, "item": v}),
                ev,
            ))
        })(),
        "plan.addBible" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            if let Some(rf_txt) = args
                .get("ref")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                let mut g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                let rf = g
                    .bible_resolve(rf_txt)
                    .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
                let verses: Vec<Value> = rf
                    .entries
                    .iter()
                    .map(|e| json!({"ch": e.ch, "v": e.v, "t": e.t}))
                    .collect();
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| rf_txt.to_string());
                drop(g);
                legacy_dispatch(core, Cmd::ItemAddBible { name, verses })
            } else {
                let verses = args
                    .get("verses")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if verses.is_empty() {
                    Err(IpcError::new(
                        codes::E_INVALID,
                        "plan.addBible 需要 ref 或 verses",
                    ))
                } else {
                    match arg_str(args, "name") {
                        Ok(name) => legacy_dispatch(core, Cmd::ItemAddBible { name, verses }),
                        Err(e) => Err(e),
                    }
                }
            }
        })(),
        "plan.rename" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let index = opt_idx("i")
                .or_else(|| opt_idx("index"))
                .unwrap_or_else(&cur_item);
            legacy_dispatch(
                core,
                Cmd::ItemRename {
                    index,
                    name: arg_str(args, "name")?,
                },
            )
        })(),
        "plan.del" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let index = opt_idx("i")
                .or_else(|| opt_idx("index"))
                .ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 i"))?;
            legacy_dispatch(core, Cmd::ItemDel { index })
        })(),
        "plan.move" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let from =
                opt_idx("from").ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 from"))?;
            let to = opt_idx("to").ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 to"))?;
            legacy_dispatch(core, Cmd::ItemMove { from, to })
        })(),
        "page.goto" => {
            let item = opt_idx("i").or_else(|| opt_idx("item"));
            let page = opt_idx("page");
            legacy_dispatch(core, Cmd::NavGoto { item, page })
        }
        "page.next" => legacy_dispatch(core, Cmd::NavPageNext),
        "page.prev" => legacy_dispatch(core, Cmd::NavPagePrev),
        "item.tpl" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let index = opt_idx("i")
                .or_else(|| opt_idx("index"))
                .unwrap_or_else(&cur_item);
            legacy_dispatch(
                core,
                Cmd::ItemSetTpl {
                    index,
                    tpl: arg_str(args, "name")?,
                },
            )
        })(),
        "item.bg" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let index = opt_idx("i")
                .or_else(|| opt_idx("index"))
                .unwrap_or_else(&cur_item);
            legacy_dispatch(
                core,
                Cmd::ItemSetBg {
                    index,
                    bg: arg_str(args, "path")?,
                },
            )
        })(),
        "page.bg" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let index = opt_idx("i")
                .or_else(|| opt_idx("index"))
                .unwrap_or_else(&cur_item);
            let (_, cur_page) = core.lock().map(|g| g.cursor()).unwrap_or((0, 0));
            let page = opt_idx("page").unwrap_or(cur_page);
            let bg = args
                .get("path")
                .or_else(|| args.get("bg"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 path"))?
                .to_string();
            legacy_dispatch(
                core,
                Cmd::PageBgSet {
                    item: index,
                    page,
                    bg,
                },
            )
        })(),
        "item.free" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let blocks = args
                .get("blocks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if blocks.is_empty() {
                return Err(IpcError::new(codes::E_INVALID, "blocks 不能为空"));
            }
            let (ci, cp) = core.lock().map(|g| g.cursor()).unwrap_or((0, 0));
            let index = opt_idx("i").unwrap_or(ci);
            let page = opt_idx("page").unwrap_or(cp);
            legacy_dispatch(
                core,
                Cmd::PageBlocksSet {
                    item: index,
                    page,
                    blocks,
                },
            )
        })(),
        "item.freeOff" => {
            let (ci, cp) = core.lock().map(|g| g.cursor()).unwrap_or((0, 0));
            let index = opt_idx("i").unwrap_or(ci);
            let page = opt_idx("page").unwrap_or(cp);
            legacy_dispatch(
                core,
                Cmd::PageBlocksSet {
                    item: index,
                    page,
                    blocks: Vec::new(),
                },
            )
        }
        "mylib.reload" => legacy_dispatch(core, Cmd::MyLibReload),
        "tags.add" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_tags_add(&arg_str(args, "name")?)
                .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
            Ok((v, Vec::new()))
        })(),
        "tags.rename" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_tags_rename(&arg_str(args, "from")?, &arg_str(args, "to")?)
                .map_err(|e| match e {
                    hc_base::err::HcError::NotFound(m) => IpcError::new(codes::E_NOT_FOUND, m),
                    other => IpcError::new(codes::E_INVALID, other.to_string()),
                })?;
            Ok((v, Vec::new()))
        })(),
        "tags.del" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_tags_del(&arg_str(args, "name")?)
                .map_err(|e| match e {
                    hc_base::err::HcError::NotFound(m) => IpcError::new(codes::E_NOT_FOUND, m),
                    other => IpcError::new(codes::E_INVALID, other.to_string()),
                })?;
            Ok((v, Vec::new()))
        })(),
        "settings.set" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut base = {
                let g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                serde_json::to_value(g.settings())
                    .map_err(|e| IpcError::new(codes::E_INTERNAL, format!("settings: {e}")))?
            };
            let patch = args.get("patch").cloned().unwrap_or_else(|| json!({}));
            if let (Some(bm), Some(pm)) = (base.as_object_mut(), patch.as_object()) {
                for (k, v) in pm {
                    bm.insert(k.clone(), v.clone());
                }
            }
            let settings: hc_model::Settings = serde_json::from_value(base).map_err(|e| {
                IpcError::new(codes::E_INVALID, format!("settings patch 解析失败: {e}"))
            })?;
            legacy_dispatch(core, Cmd::SettingsSet { settings })
        })(),
        "songs.setLyrics" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let id = args.get("id").and_then(Value::as_i64);
            let name = if id.is_none() {
                Some(arg_str(args, "name")?)
            } else {
                args.get("name").and_then(Value::as_str).map(str::to_string)
            };
            let sections = args.get("sections").cloned();
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let r = g.old_song_set_lyrics(id, name.as_deref(), sections.as_ref());
            let out = finish(&mut g, r);
            match &out {
                Err(e) if e.code == codes::E_INVALID && e.message.contains("我的歌库里没有") => {
                    Err(IpcError::new(codes::E_NOT_FOUND, e.message.clone()))
                }
                _ => out,
            }
        })(),
        "songs.lib.create" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_song_lib_create(&arg_str(args, "name")?)
                .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
            Ok((v, Vec::new()))
        })(),
        "songs.lib.delete" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let name = args
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| args.get("name").and_then(Value::as_str).map(str::to_string))
                .ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 name"))?;
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g.old_song_lib_delete(&name).map_err(|e| match e {
                hc_base::err::HcError::NotFound(m) => IpcError::new(codes::E_NOT_FOUND, m),
                other => IpcError::new(codes::E_INVALID, other.to_string()),
            })?;
            Ok((v, Vec::new()))
        })(),
        "plan.setText" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let sections = match args.get("sections") {
                Some(v) if !v.is_null() => Some(
                    serde_json::from_value::<Vec<Section>>(v.clone())
                        .map_err(|e| IpcError::new(codes::E_INVALID, format!("sections: {e}")))?,
                ),
                _ => None,
            };
            let lines = match args.get("lines") {
                Some(v) if !v.is_null() => Some(
                    serde_json::from_value::<Vec<String>>(v.clone())
                        .map_err(|e| IpcError::new(codes::E_INVALID, format!("lines: {e}")))?,
                ),
                _ => None,
            };
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let r = g.old_plan_set_text(opt_idx("i"), sections, lines);
            let out = finish(&mut g, r);
            match &out {
                Err(e) if e.message.contains("项不存在") => {
                    Err(IpcError::new(codes::E_NOT_FOUND, e.message.clone()))
                }
                _ => out,
            }
        })(),
        "item.use" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let tag = args.get("use").and_then(Value::as_str).unwrap_or("");
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let r = g.old_item_use(opt_idx("i"), tag);
            let out = finish(&mut g, r);
            match &out {
                Err(e) if e.message.contains("项不存在") => {
                    Err(IpcError::new(codes::E_NOT_FOUND, e.message.clone()))
                }
                _ => out,
            }
        })(),
        "plan.useFilter" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let tag = args.get("use").and_then(Value::as_str).unwrap_or("");
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g.old_plan_use_filter(tag);
            Ok((v, Vec::new()))
        })(),
        "tpl.use" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let name = args.get("name").and_then(Value::as_str).map(str::to_string);
            let tag = args.get("use").and_then(Value::as_str).unwrap_or("");
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let r = g.old_tpl_use(name.as_deref(), tag);
            finish(&mut g, r)
        })(),
        "item.freeEdit" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let on = args.get("on").and_then(Value::as_bool);
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_item_free_edit(opt_idx("i"), on)
                .map_err(|e| IpcError::new(codes::E_NOT_FOUND, e.to_string()))?;
            Ok((v, Vec::new()))
        })(),
        "lib.items" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let m = g
                .materials_value()
                .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
            let all = m
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let tag = args.get("tag").and_then(Value::as_str).unwrap_or("");
            let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
            let kw = args
                .get("kw")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_lowercase();
            let lim = args
                .get("limit")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .unwrap_or(60) as usize;
            let mut items: Vec<Value> = Vec::new();
            let mut total = 0usize;
            for it in &all {
                let t = it.get("tag").and_then(Value::as_str).unwrap_or("");
                let k = it.get("kind").and_then(Value::as_str).unwrap_or("");
                if !tag.is_empty() && t != tag {
                    continue;
                }
                if !kind.is_empty() && k != kind {
                    continue;
                }
                if !kw.is_empty() {
                    let name = it
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase();
                    let path = it
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase();
                    if !name.contains(&kw) && !path.contains(&kw) {
                        continue;
                    }
                }
                total += 1;
                if items.len() < lim {
                    let size = it.get("size").and_then(Value::as_f64).unwrap_or(0.0);
                    let mb = ((size / 1_048_576.0) * 10.0).round() / 10.0;
                    items.push(json!({
                        "name": it.get("name").cloned().unwrap_or(Value::Null),
                        "tag": t,
                        "kind": k,
                        "file": it.get("path").cloned().unwrap_or(Value::Null),
                        "mb": mb,
                    }));
                }
            }
            let tags = m.get("tags").cloned().unwrap_or_else(|| json!([]));
            Ok((
                json!({"total": total, "tags": tags, "items": items}),
                Vec::new(),
            ))
        })(),
        "lib.apply" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let raw = args.get("file").and_then(Value::as_str).unwrap_or("");
            let f = raw.strip_prefix("素材库/").unwrap_or(raw).to_string();
            if f.is_empty() {
                return Err(IpcError::new(
                    codes::E_INVALID,
                    "要给 file（素材库里的相对路径）",
                ));
            }
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let m = g
                .materials_value()
                .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
            let items = m
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let hit = items
                .iter()
                .find(|i| {
                    i.get("path").and_then(Value::as_str) == Some(f.as_str())
                        || i.get("file").and_then(Value::as_str) == Some(f.as_str())
                        || i.get("name").and_then(Value::as_str) == Some(f.as_str())
                })
                .cloned()
                .ok_or_else(|| IpcError::new(codes::E_NOT_FOUND, format!("素材库里没有：{f}")))?;
            let bg = hit
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let idx = g.cursor().0;
            let ev = g
                .dispatch(Cmd::ItemSetBg {
                    index: idx,
                    bg: bg.clone(),
                })
                .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
            let _ = g.write_prompter_state();
            let _ = g.write_live_state();
            let ipc: Vec<IpcEvent> = ev.iter().map(event_to_ipc).collect();
            Ok((
                json!({
                    "i": idx,
                    "bg": bg,
                    "name": hit.get("name").cloned().unwrap_or(Value::Null),
                    "kind": hit.get("kind").cloned().unwrap_or(Value::Null),
                }),
                ipc,
            ))
        })(),
        "bible.versions" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g
                .old_bible_versions()
                .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
            Ok((v, Vec::new()))
        })(),
        "bible.version" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let key = arg_str(args, "key")?;
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g.old_bible_version(&key).map_err(|e| match e {
                hc_base::err::HcError::NotFound(m) => IpcError::new(codes::E_NOT_FOUND, m),
                other => IpcError::new(codes::E_INVALID, other.to_string()),
            })?;
            Ok((v, Vec::new()))
        })(),
        "home.show" | "home.hide" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g.old_home(if cmd == "home.show" { "show" } else { "hide" }, None, None);
            Ok((v, Vec::new()))
        })(),
        "home.manage" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let on = args.get("on").and_then(Value::as_bool);
            let pick = args.get("pick").and_then(Value::as_array).map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            });
            let mut g = core
                .lock()
                .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
            let v = g.old_home("manage", on, pick);
            Ok((v, Vec::new()))
        })(),
        "sessions.reorder" | "session.reorder" => {
            (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
                let ids = arg_ids(args, "ids")?;
                let mut g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                let v = g
                    .reorder_sessions(&ids)
                    .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
                Ok((v, vec![IpcEvent::new("SessionsChanged", json!({}))]))
            })()
        }
        "session.setThumb" | "session.setthumb" => {
            (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
                let id = arg_str(args, "id")?;
                let thumb = arg_str(args, "thumb")?;
                let mut g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                let v = g
                    .set_session_thumb(&id, &thumb)
                    .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
                Ok((v, vec![IpcEvent::new("SessionsChanged", json!({}))]))
            })()
        }
        "session.importPC" | "session.importPect" => {
            (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
                // P9-4 接线：importPC 吃旧节目单 JSON / 旧 plan 目录；importPect 吃 .pect/.pcast zip（新容器或旧版 index+素材）
                let path = args
                    .get("path")
                    .or_else(|| args.get("file"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        IpcError::new(codes::E_INVALID, "缺少 path（场次包/节目单文件路径）")
                    })?
                    .to_string();
                emit_transfer("import", 5, "正在读取场次包…");
                let p = std::path::PathBuf::from(&path);
                let bytes = if cmd == "session.importPC" && p.is_dir() {
                    let cand = ["index", "index.json", "plan.json"]
                        .iter()
                        .map(|n| p.join(n))
                        .find(|x| x.is_file())
                        .or_else(|| {
                            std::fs::read_dir(&p).ok().and_then(|rd| {
                                rd.flatten().map(|e| e.path()).find(|x| {
                                    x.extension()
                                        .and_then(|e| e.to_str())
                                        .map(|s| s.eq_ignore_ascii_case("json"))
                                        .unwrap_or(false)
                                })
                            })
                        })
                        .ok_or_else(|| {
                            IpcError::new(codes::E_NOT_FOUND, "目录里找不到节目单 JSON")
                        })?;
                    std::fs::read(&cand)
                        .map_err(|e| IpcError::new(codes::E_INVALID, format!("读取失败：{e}")))?
                } else if cmd == "session.importPect" {
                    // 大 .pect（zip 含几百 MB 视频）不整包读入内存，改为后面流式解包到磁盘
                    Vec::new()
                } else {
                    std::fs::read(&p)
                        .map_err(|e| IpcError::new(codes::E_INVALID, format!("读取失败：{e}")))?
                };
                let mut sig = [0u8; 6];
                let is_7z_sig = std::fs::File::open(&p)
                    .and_then(|mut f| {
                        use std::io::Read;
                        f.read_exact(&mut sig).map(|_| sig)
                    })
                    .map(|s| {
                        // 7z 签名，或 RAR4/RAR5 签名（6.3 导出的 .HC 就是 RAR 容器，扩展名仍是 .HC）
                        s == [0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]
                            || (s[0] == 0x52 && s[1] == 0x61 && s[2] == 0x72 && s[3] == 0x21)
                    })
                    .unwrap_or(false);
                // P1-8：.rar 也交给 7-Zip 解包（7z.exe x 支持 rar；与 6.3 导入 .rar 同口径）
                let is_7z = is_7z_sig
                    || p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("rar"))
                        .unwrap_or(false);
                let stamp0 = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let stream_out = if cmd == "session.importPect" && !is_7z {
                    let dir = core.lock().ok().and_then(|g| g.data_root_dir().ok());
                    dir.map(|d| {
                        d.join("imports")
                            .join(format!("{}-{stamp0}", std::process::id()))
                    })
                } else {
                    None
                };
                let (mut plan, files, name_hint, extracted_pre) = if cmd == "session.importPC"
                    && !p.is_dir()
                {
                    let mut v: Value = serde_json::from_slice(&bytes).map_err(|e| {
                        IpcError::new(codes::E_INVALID, format!("节目单 JSON 解析失败：{e}"))
                    })?;
                    emit_transfer("import", 55, "正在解析节目单…");
                    // P1-8：6.3 导出节目单 JSON 形状 `{app,kind,name,plan:{items:[…]}}` —— 取出内层 plan
                    if !v.get("items").map(Value::is_array).unwrap_or(false)
                        && !hc_import::is_legacy_plan(&v)
                    {
                        if let Some(pv) = v.get("plan").filter(|p| {
                            p.get("items").map(Value::is_array).unwrap_or(false)
                                || hc_import::is_legacy_plan(p)
                        }) {
                            v = pv.clone();
                        }
                    }
                    (v, Vec::new(), String::new(), 0usize)
                } else if cmd == "session.importPect" {
                    // B5：旧版 .pect 可能是 zip（index+素材）或 7z 容器；zip 走流式落盘避免大包撑爆内存
                    if is_7z {
                        emit_transfer("import", 15, "正在解压场次包…");
                        let (v, f) = hc_import::unpack_7z_archive(&p)
                            .map_err(|e| IpcError::new(codes::E_INVALID, e))?;
                        emit_transfer("import", 72, "正在整理节目单…");
                        (v, f, String::new(), 0usize)
                    } else {
                        let od = stream_out.clone().ok_or_else(|| {
                            IpcError::new(codes::E_INTERNAL, "无法取得 data 目录（stream import）")
                        })?;
                        emit_transfer("import", 12, "正在解包场次包…");
                        let mut last_pct = 12u8;
                        let (v, f, n) = {
                            let mut cb = |done: usize, total: usize| {
                                let frac = if total > 0 {
                                    done as f64 / total as f64
                                } else {
                                    0.0
                                };
                                let pct = (12.0 + frac * 62.0).round().clamp(12.0, 74.0) as u8;
                                if pct != last_pct {
                                    last_pct = pct;
                                    emit_transfer(
                                        "import",
                                        pct,
                                        &format!("正在解包素材 {done}/{total}"),
                                    );
                                }
                            };
                            hc_import::unpack_zip_stream_to_dir_with_progress(
                                &p,
                                &od,
                                Some(&mut cb),
                            )
                        }
                        .map_err(|e| IpcError::new(codes::E_INVALID, e))?;
                        emit_transfer("import", 78, "正在整理节目单…");
                        (v, f, String::new(), n)
                    }
                } else {
                    let (v, f) = hc_import::unpack_archive(&bytes)
                        .map_err(|e| IpcError::new(codes::E_INVALID, e))?;
                    (v, f, String::new(), 0usize)
                };
                emit_transfer("import", 84, "正在恢复场次…");
                let hint = if name_hint.is_empty() {
                    p.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("导入的场次")
                        .to_string()
                } else {
                    name_hint
                };
                let mut g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                let mut extracted = extracted_pre;
                let mut rewritten = 0usize;
                if extracted_pre > 0 {
                    if let Some(od) = stream_out.as_ref() {
                        rewritten = hc_import::rewrite_plan_media(&mut plan, od, &files);
                    }
                } else if !files.is_empty() {
                    if let Ok(dir) = g.data_root_dir() {
                        let stamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis())
                            .unwrap_or(0);
                        let out_dir = dir
                            .join("imports")
                            .join(format!("{}-{stamp}", std::process::id()));
                        if let Ok(n) = hc_import::write_archive_files(&files, &out_dir) {
                            extracted = n;
                        }
                        if extracted > 0 {
                            rewritten = hc_import::rewrite_plan_media(&mut plan, &out_dir, &files);
                        }
                    }
                }
                // 旧版 `{list:[…]}` 节目单：素材路径已重写到本机后，按旧版 convertPlan faithful 语义转新 Plan v2
                if hc_import::is_legacy_plan(&plan) {
                    plan = hc_import::convert_legacy_plan(&plan).map_err(|e| {
                        IpcError::new(codes::E_INVALID, format!("旧版节目单转换失败：{e}"))
                    })?;
                }
                let name_out = plan
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(&hint)
                    .to_string();
                // P1-8：导入目标二选一 —— append/mergeInto=接到当前节目单末尾；否则存成新场次卡片。
                let want_append = args.get("append").and_then(Value::as_bool).unwrap_or(false)
                    || args
                        .get("mergeInto")
                        .and_then(Value::as_str)
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false);
                if want_append && g.current_session().is_some() {
                    let (added, total, evs) = g
                        .append_imported_plan(&plan, &hint, "import-append")
                        .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
                    let ipc: Vec<IpcEvent> = evs.iter().map(event_to_ipc).collect();
                    let _ = g.write_prompter_state();
                    let _ = g.write_live_state();
                    emit_transfer("import", 94, "已追加到当前节目单");
                    return Ok((
                        json!({"ok": true, "merged": true, "appended": added, "total": total, "name": name_out, "files": files.len(), "extracted": extracted, "rewritten": rewritten}),
                        ipc,
                    ));
                }
                let id = g
                    .import_plan_value(
                        &plan,
                        &hint,
                        if cmd == "session.importPect" {
                            "import-pect"
                        } else {
                            "import-pc"
                        },
                    )
                    .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
                emit_transfer("import", 96, "导入完成");
                Ok((
                    json!({"ok": true, "id": id, "session": id, "name": name_out, "files": files.len(), "extracted": extracted, "rewritten": rewritten}),
                    Vec::new(),
                ))
            })()
        }
        "session.exportPect" | "session.exportPptx" => {
            (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
                // P9-4 导出接线：场次包 .pcast/.pect（zip manifest+plan）与 PPTX（每页一张 slide）
                let path = arg_str(args, "path")?;
                emit_transfer("export", 8, "正在收集节目单…");
                let g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                let plan_val = serde_json::to_value(g.plan())
                    .map_err(|e| IpcError::new(codes::E_INTERNAL, format!("plan 序列化：{e}")))?;
                let bytes = if cmd == "session.exportPect" {
                    hc_import::pack_archive("pcast", &plan_val, &[])
                        .map_err(|e| IpcError::new(codes::E_INTERNAL, e))?
                } else {
                    let name = g.plan().name.clone();
                    let mut slides: Vec<Vec<String>> = Vec::new();
                    // 每一页都导出一张幻灯片（含歌名 cover / 歌词页 / 经文每 4 节一页 / text 每页 / 自由块）
                    for (ii, it) in g.plan().items.iter().enumerate() {
                        let iname = it.name().to_string();
                        let pc = it.page_count();
                        for pi in 0..pc {
                            let mut lines: Vec<String> = vec![iname.clone()];
                            if let Some(pg) = hc_model::page::page_content(g.plan(), ii, pi) {
                                if let Some(t) = pg.title.as_deref() {
                                    let t = t.trim();
                                    if !t.is_empty() && t != iname {
                                        lines.push(t.to_string());
                                    }
                                }
                                for l in &pg.lines {
                                    let t = l.trim();
                                    if !t.is_empty() {
                                        lines.push(t.to_string());
                                    }
                                }
                                for b in &pg.blocks {
                                    if b.is_img() {
                                        continue;
                                    }
                                    let mut text = b.text().to_string();
                                    if text.trim().is_empty() {
                                        text = b
                                            .runs()
                                            .iter()
                                            .map(|r| r.text.as_str())
                                            .collect::<String>();
                                    }
                                    for ln in text.lines() {
                                        let t = ln.trim();
                                        if !t.is_empty() {
                                            lines.push(t.to_string());
                                        }
                                    }
                                }
                            }
                            slides.push(lines);
                        }
                    }
                    if slides.is_empty() {
                        slides.push(vec!["空场次".to_string()]);
                    }
                    hc_import::build_pptx(&name, &slides)
                        .map_err(|e| IpcError::new(codes::E_INTERNAL, e))?
                };
                drop(g);
                emit_transfer("export", 86, "正在写入文件…");
                std::fs::write(&path, &bytes)
                    .map_err(|e| IpcError::new(codes::E_INVALID, format!("写文件失败：{e}")))?;
                emit_transfer("export", 96, "导出完成");
                Ok((
                    json!({"ok": true, "path": path, "bytes": bytes.len()}),
                    Vec::new(),
                ))
            })()
        }
        // W7c：导出菜单的 3 个新后端 —— 新版工程包 .pcast / 旧版工程包 .pect / 便携包 zip
        "session.exportPcast" | "session.exportPectOld" | "session.exportPortable" => {
            (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
                let path = arg_str(args, "path")?;
                emit_transfer("export", 6, "正在收集节目单与素材…");
                let (plan_val, root, cur_session) = {
                    let g = core
                        .lock()
                        .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                    let pv = serde_json::to_value(g.plan()).map_err(|e| {
                        IpcError::new(codes::E_INTERNAL, format!("plan 序列化：{e}"))
                    })?;
                    let root = g
                        .data_root_dir()
                        .ok()
                        .and_then(|d| d.parent().map(|p| p.to_path_buf()))
                        .unwrap_or_default();
                    let cur = g.current_session().map(|s| s.to_string());
                    (pv, root, cur)
                };
                let av = env!("CARGO_PKG_VERSION");
                let r = if cmd == "session.exportPortable" {
                    emit_transfer("export", 20, "正在打包软件、场次与素材…");
                    let out = hc_import::portable::export_portable(
                        std::path::Path::new(&path),
                        &root,
                        cur_session.as_deref(),
                        av,
                    )
                    .map_err(|e| IpcError::new(codes::E_INVALID, e))?;
                    emit_transfer("export", 94, "导出完成");
                    out
                } else if cmd == "session.exportPcast" {
                    let assets = hc_base::paths::Paths::load(&root)
                        .map(|p| p.assets_root)
                        .unwrap_or_else(|_| root.join("assets"));
                    emit_transfer("export", 12, "正在打包素材…");
                    let mut last_pct = 12u8;
                    let packed = {
                        let mut cb = |idx: usize, total: usize, done: u64, total_bytes: u64| {
                            let frac = if total_bytes > 0 {
                                done as f64 / total_bytes as f64
                            } else {
                                0.0
                            };
                            let pct = (12.0 + frac * 68.0).round().clamp(12.0, 80.0) as u8;
                            if pct != last_pct {
                                last_pct = pct;
                                emit_transfer(
                                    "export",
                                    pct,
                                    &format!("正在打包素材 {idx}/{total}"),
                                );
                            }
                        };
                        hc_import::compat::pack_pcast_with_progress(
                            &plan_val,
                            &assets,
                            av,
                            Some(&mut cb),
                        )
                    };
                    let (bytes, rep) = packed.map_err(|e| IpcError::new(codes::E_INVALID, e))?;
                    emit_transfer("export", 86, "正在写入文件…");
                    std::fs::write(&path, &bytes)
                        .map_err(|e| IpcError::new(codes::E_INVALID, format!("写文件失败：{e}")))?;
                    emit_transfer("export", 96, "导出完成");
                    json!({"ok": true, "path": path, "bytes": bytes.len(), "media": rep.media, "mediaBytes": rep.media_bytes, "missing": rep.missing})
                } else {
                    emit_transfer("export", 25, "正在扫描素材并构建旧版包…");
                    let assets = hc_base::paths::Paths::load(&root)
                        .map(|p| p.assets_root)
                        .unwrap_or_else(|_| root.join("assets"));
                    let (bytes, rep) = hc_import::compat::pack_pect_old(&plan_val, &assets, av)
                        .map_err(|e| IpcError::new(codes::E_INVALID, e))?;
                    emit_transfer("export", 82, "正在写入文件…");
                    std::fs::write(&path, &bytes)
                        .map_err(|e| IpcError::new(codes::E_INVALID, format!("写文件失败：{e}")))?;
                    emit_transfer("export", 96, "导出完成");
                    json!({"ok": true, "path": path, "bytes": bytes.len(), "media": rep.media, "mediaBytes": rep.media_bytes, "missing": rep.missing})
                };
                Ok((r, Vec::new()))
            })()
        }
        // P1-6：倒计时节目"点击从原秒数重新计时"（只改运行态 cdStart，不弄脏节目单）
        "item.cdReset" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            let item = arg_usize(args, "item")?;
            let start_ms = args
                .get("startMs")
                .or_else(|| args.get("start_ms"))
                .and_then(Value::as_i64);
            legacy_dispatch(core, Cmd::ItemCdReset { item, start_ms })
        })(),
        // P1-8：给 6.3 读回的 .HC/.7z（7z + pc-console-pect index）与无素材节目单 .json
        "session.exportHc" | "session.exportJson" => {
            (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
                let path = arg_str(args, "path")?;
                emit_transfer("export", 8, "正在收集节目单…");
                let g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                let plan_val = serde_json::to_value(g.plan())
                    .map_err(|e| IpcError::new(codes::E_INTERNAL, format!("plan 序列化：{e}")))?;
                let root = g
                    .data_root_dir()
                    .ok()
                    .and_then(|d| d.parent().map(|p| p.to_path_buf()))
                    .unwrap_or_default();
                drop(g);
                if cmd == "session.exportJson" {
                    let items = plan_val
                        .get("items")
                        .and_then(Value::as_array)
                        .map(|a| a.len())
                        .unwrap_or(0);
                    if items == 0 {
                        return Err(IpcError::new(
                            codes::E_INVALID,
                            "当前场次没有节目，导不出节目单",
                        ));
                    }
                    let name = plan_val
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("未命名场次");
                    let payload = json!({
                        "app": "pc-console",
                        "kind": "plan",
                        "version": 2,
                        "name": name,
                        "exportedAt": hc_base::time::now_local(),
                        "count": items,
                        "plan": plan_val,
                    });
                    let bytes = serde_json::to_vec_pretty(&payload)
                        .map_err(|e| IpcError::new(codes::E_INTERNAL, e.to_string()))?;
                    emit_transfer("export", 86, "正在写入文件…");
                    std::fs::write(&path, &bytes)
                        .map_err(|e| IpcError::new(codes::E_INVALID, format!("写文件失败：{e}")))?;
                    emit_transfer("export", 96, "导出完成");
                    return Ok((
                        json!({"ok": true, "path": path, "bytes": bytes.len(), "items": items}),
                        Vec::new(),
                    ));
                }
                emit_transfer("export", 35, "正在打包场次包…");
                let assets = hc_base::paths::Paths::load(&root)
                    .map(|p| p.assets_root)
                    .unwrap_or_else(|_| root.join("assets"));
                let bytes = hc_import::pack_hc_7z(
                    &plan_val,
                    std::path::Path::new(&path),
                    env!("CARGO_PKG_VERSION"),
                    &assets,
                )
                .map_err(|e| IpcError::new(codes::E_INVALID, e))?;
                emit_transfer("export", 96, "导出完成");
                Ok((
                    json!({"ok": true, "path": path, "bytes": bytes}),
                    Vec::new(),
                ))
            })()
        }
        "session.delMany" => (|| -> Result<(Value, Vec<IpcEvent>), IpcError> {
            legacy_dispatch(
                core,
                Cmd::SessionDel {
                    ids: arg_ids(args, "ids")?,
                },
            )
        })(),
        "save.now" => legacy_dispatch(core, Cmd::SaveNow),
        // 其余名字（含已在 handle/map_cmd 里实现的旧名）不在这里拦——交回主流程；
        // 真没人认领的旧 83 名在 handle 的 map_cmd 失败处统一改报 E_NOT_SUPPORTED「尚未迁移」
        _ => return None,
    };
    Some(r)
}

/// 命令字符串（旧版 API 函数名 / docs/03 §3 内部命令）→ `Cmd`。
pub fn map_cmd(cmd: &str, args: &Value) -> Result<Cmd, IpcError> {
    Ok(match cmd {
        // 导航
        "nav.itemPrev" => Cmd::NavItemPrev,
        "nav.itemNext" => Cmd::NavItemNext,
        "nav.pagePrev" => Cmd::NavPagePrev,
        "nav.pageNext" => Cmd::NavPageNext,
        "nav.goto" => Cmd::NavGoto {
            item: arg_opt_usize(args, "item"),
            page: arg_opt_usize(args, "page"),
        },
        "nav.gotoNo" => {
            let n = args
                .get("no")
                .and_then(Value::as_u64)
                .ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 no"))?;
            Cmd::NavGotoNo(n as u8)
        }
        // 撤销 / 保存
        "undo" => Cmd::Undo,
        "redo" => Cmd::Redo,
        "saveNow" | "plan.save" => Cmd::SaveNow,
        // 手机/LAN 整单写入转 core：内存、节目单和桌面 UI 同步更新（不再只写盘）
        "plan.replace" => Cmd::PlanReplace {
            plan: args
                .get("plan")
                .cloned()
                .ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少 plan"))?,
        },
        // 场次（P7-3 首页/场次）
        "session.new" => Cmd::SessionNew {
            name: arg_str(args, "name")?,
        },
        "session.open" => Cmd::SessionOpen {
            id: arg_str(args, "id")?,
        },
        "session.copy" | "session.dup" => Cmd::SessionCopy {
            id: arg_str(args, "id")?,
            name: args.get("name").and_then(Value::as_str).map(str::to_string),
        },
        "session.rename" => Cmd::SessionRename {
            id: arg_str(args, "id")?,
            name: arg_str(args, "name")?,
        },
        "session.save" => Cmd::SessionSave,
        "session.del" | "session.delete" => Cmd::SessionDel {
            ids: arg_ids(args, "ids")?,
        },
        // 节目项
        "item.addText" => {
            let lines: Vec<String> = args
                .get("lines")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| IpcError::new(codes::E_INVALID, format!("lines: {e}")))?
                .unwrap_or_default();
            Cmd::ItemAddText {
                name: arg_str(args, "name")?,
                lines,
            }
        }
        "item.addBlank" => Cmd::ItemAddBlank,
        "song.add" => Cmd::SongAdd {
            name: arg_str(args, "name")?,
            sections: arg_sections(args, "sections")?,
            lib: args.get("lib").and_then(Value::as_str).map(str::to_string),
        },
        "item.addSong" => Cmd::ItemAddSong {
            name: arg_str(args, "name")?,
            sections: arg_sections(args, "sections")?,
            lib: args.get("lib").and_then(Value::as_str).map(str::to_string),
        },
        "item.addBible" => {
            let verses = args
                .get("verses")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Cmd::ItemAddBible {
                name: arg_str(args, "name")?,
                verses,
            }
        }
        "item.addAudio" => Cmd::ItemAddAudio {
            name: arg_str(args, "name")?,
            src: arg_str(args, "src")?,
        },
        "item.addVideo" => Cmd::ItemAddVideo {
            name: arg_str(args, "name")?,
            src: arg_str(args, "src")?,
            online: args.get("online").and_then(Value::as_bool).unwrap_or(false),
        },
        "item.del" => Cmd::ItemDel {
            index: arg_usize(args, "index")?,
        },
        "item.move" => Cmd::ItemMove {
            from: arg_usize(args, "from")?,
            to: arg_usize(args, "to")?,
        },
        "item.rename" => Cmd::ItemRename {
            index: arg_usize(args, "index")?,
            name: arg_str(args, "name")?,
        },
        "item.setText" | "setText" => Cmd::ItemSetText {
            index: arg_usize(args, "index")?,
            page: arg_opt_usize(args, "page").unwrap_or(0),
            text: arg_str(args, "text")?,
        },
        "page.labelSet" | "item.setLabel" => Cmd::PageLabelSet {
            index: arg_usize(args, "index")?,
            page: arg_opt_usize(args, "page").unwrap_or(0),
            label: args
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        },
        "item.copy" => Cmd::ItemCopy {
            index: arg_usize(args, "index")?,
        },
        "item.cut" => Cmd::ItemCut {
            index: arg_usize(args, "index")?,
        },
        "item.pasteAfter" => Cmd::ItemPasteAfter {
            index: arg_usize(args, "index")?,
        },
        "item.delMany" => Cmd::ItemDelMany {
            indices: arg_usizes(args, "indices")?,
        },
        "item.copyMany" => Cmd::ItemCopyMany {
            indices: arg_usizes(args, "indices")?,
        },
        "item.cutMany" => Cmd::ItemCutMany {
            indices: arg_usizes(args, "indices")?,
        },
        "item.setTpl" => Cmd::ItemSetTpl {
            index: arg_usize(args, "index")?,
            tpl: opt_text(args, "tpl"),
        },
        "item.secOp" => Cmd::ItemSecOp {
            index: arg_usize(args, "index")?,
            page: arg_usize(args, "page")?,
            op: arg_str(args, "op")?,
            text: args.get("text").and_then(Value::as_str).map(str::to_string),
            after: args
                .get("after")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        "item.adoptMylib" => Cmd::ItemAdoptMylib {
            index: arg_usize(args, "index")?,
            lib: args.get("lib").and_then(Value::as_str).map(str::to_string),
        },
        "item.setBg" => Cmd::ItemSetBg {
            index: arg_usize(args, "index")?,
            bg: opt_text(args, "bg"),
        },
        "item.setPlaySeq" => Cmd::ItemSetPlaySeq {
            index: arg_usize(args, "index")?,
            seq: args
                .get("seq")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_u64)
                        .map(|v| v as usize)
                        .collect()
                })
                .unwrap_or_default(),
        },
        "plan.clear" => Cmd::PlanClear,
        "plan.musicDel" => Cmd::MusicDel {
            index: arg_usize(args, "index")?,
        },
        // A5：6.3 addOnlineMusic / addLocalMusic —— 往 plan.musicList 末尾加一首
        "plan.musicAdd" => Cmd::MusicAdd {
            title: arg_str(args, "title")?,
            src: arg_str(args, "src")?,
            online: args.get("online").and_then(Value::as_bool).unwrap_or(false),
        },
        "plan.newService" => Cmd::PlanNewService {
            name: arg_str(args, "name")?,
        },
        "plan.splice" => Cmd::PlanSplice {
            song: arg_str(args, "song")?,
            at: arg_opt_usize(args, "at"),
        },
        // 2026-12-27 P0-3：整份节目单粘贴 / 节目单改名（6.3 左上角节目单标题菜单）
        "plan.pasteItems" => Cmd::PlanPasteItems {
            items: args
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 items（节目项数组）"))?,
        },
        "plan.addItems" => Cmd::PlanAddItems {
            items: args
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| {
                    IpcError::new(codes::E_INVALID, "缺少参数 items（要添加的节目项数组）")
                })?,
            at: arg_opt_usize(args, "at"),
        },
        "plan.setName" => Cmd::PlanSetName {
            name: arg_str(args, "name")?,
        },
        "page.add" => Cmd::PageAdd {
            item: arg_usize(args, "item")?,
        },
        "page.copy" => Cmd::PageCopy {
            item: arg_usize(args, "item")?,
            page: arg_usize(args, "page")?,
        },
        "page.paste" => Cmd::PagePaste {
            item: arg_usize(args, "item")?,
            page: arg_usize(args, "page")?,
        },
        "page.cut" => Cmd::PageCut {
            item: arg_usize(args, "item")?,
            page: arg_usize(args, "page")?,
        },
        "page.copyMany" => Cmd::PageCopyMany {
            item: arg_usize(args, "item")?,
            pages: arg_usizes(args, "pages")?,
        },
        "page.cutMany" => Cmd::PageCutMany {
            item: arg_usize(args, "item")?,
            pages: arg_usizes(args, "pages")?,
        },
        "page.delete" => Cmd::PageDelete {
            item: arg_usize(args, "item")?,
            pages: arg_usizes(args, "pages")?,
        },
        "page.move" => Cmd::PageMove {
            item: arg_usize(args, "item")?,
            from: arg_usize(args, "from")?,
            to: arg_usize(args, "to")?,
        },
        "page.bgSet" => Cmd::PageBgSet {
            item: arg_usize(args, "item")?,
            page: arg_usize(args, "page")?,
            bg: opt_text(args, "bg"),
        },
        "page.bgColorSet" => Cmd::PageBgColorSet {
            item: arg_usize(args, "item")?,
            page: arg_usize(args, "page")?,
            color: opt_text(args, "color"),
        },
        // P7-8：整页自由块替换（逐字编辑写 pageTextBlocks[page]）
        "page.blocksSet" => Cmd::PageBlocksSet {
            item: arg_usize(args, "item")?,
            page: arg_usize(args, "page")?,
            blocks: args
                .get("blocks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        },
        // 段落 / 样式 / 模板 / 组合（P7-5 前置「痛点专项」）
        // 注：style.set / style.reset 在 handle() 里先行解析（item 缺省=当前项、patch 局部合并），不会走到这里
        "sec.move" => Cmd::SecMove {
            item: arg_usize(args, "item")?,
            from: arg_usize(args, "from")?,
            to: arg_usize(args, "to")?,
        },
        "tpl.save" => {
            let v = args
                .get("template")
                .cloned()
                .ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 template"))?;
            let template: Template = serde_json::from_value(v)
                .map_err(|e| IpcError::new(codes::E_INVALID, format!("template: {e}")))?;
            Cmd::TplSave { template }
        }
        "tpl.delete" => Cmd::TplDelete {
            name: arg_str(args, "name")?,
        },
        "tpl.rename" => Cmd::TplRename {
            from: arg_str(args, "from")?,
            to: arg_str(args, "to")?,
        },
        "tpl.copy" => Cmd::TplCopy {
            from: arg_str(args, "from")?,
            to: arg_str(args, "to")?,
        },
        "tpl.default" => Cmd::TplDefault {
            // 旧版 `tpl.default {name}` 可省 kind → core 按模板清单推断
            kind: args
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            name: arg_str(args, "name")?,
        },
        "tpl.applyAll" => Cmd::TplApplyAll {
            // 旧版缺省 kind = "song"
            kind: args
                .get("kind")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("song")
                .to_string(),
        },
        "combo.save" => Cmd::ComboSave {
            name: arg_str(args, "name")?,
            item: arg_usize(args, "item")?,
        },
        "combo.apply" => Cmd::ComboApply {
            name: arg_str(args, "name")?,
            item: arg_usize(args, "item")?,
        },
        "combo.del" | "combo.delete" => Cmd::ComboDel {
            name: arg_str(args, "name")?,
        },
        // 媒体（P6-4）：media.cmd {target, action, args} → 广播 MediaCmd；media.stateSet 上报 MediaState
        "media.cmd" => Cmd::Media {
            action: arg_str(args, "action")?,
            target: arg_str(args, "target")?,
            args: args.get("args").cloned().unwrap_or_else(|| json!({})),
        },
        "media.stateSet" => Cmd::MediaStateSet {
            state: args.get("state").cloned().unwrap_or(Value::Null),
        },
        // 通知
        "notice.set" => Cmd::NoticeSet {
            text: arg_str(args, "text")?,
        },
        "notice.clear" => Cmd::NoticeClear,
        // 投屏（P7-6：F5 开/关投屏 → display-svc 收 DisplayCmd）
        "display.cmd" => Cmd::Display {
            action: arg_str(args, "action")?,
            monitor: arg_opt_usize(args, "monitor"),
        },
        "display.open" => Cmd::Display {
            action: "fullscreen".into(),
            monitor: arg_opt_usize(args, "monitor"),
        },
        "display.show" => Cmd::DisplayShow {
            item: arg_opt_usize(args, "item"),
            page: arg_opt_usize(args, "page"),
        },
        "display.close" => Cmd::Display {
            action: "hide".into(),
            monitor: None,
        },
        // T04：投影冻结（只锁投影输出当前页，不冻结内容；不落盘）
        "display.freeze" => Cmd::DisplayFreeze {
            frozen: args
                .get("frozen")
                .and_then(Value::as_bool)
                .ok_or_else(|| IpcError::new(codes::E_INVALID, "缺少参数 frozen"))?,
        },
        // W9b-2（A1）：媒体播放条 → 投影窗（视频/音频节目的 播放暂停/跳转/循环/音量/停止）
        "video.cmd" => Cmd::VideoCmd {
            action: arg_str(args, "action")?,
            value: args.get("value").and_then(Value::as_f64),
        },
        // W9b-2（A1）：投影窗上报节目媒体状态（display-svc → core → 界面媒体条，VideoState 事件）
        "display.videoState" => Cmd::VideoStateSet {
            state: args.get("state").cloned().unwrap_or_else(|| args.clone()),
        },
        // W9b-2（A1）：6.3 item.loop / volume / smartDuck 落盘（可撤销）
        "item.setMediaOpts" => Cmd::ItemSetMediaOpts {
            index: arg_usize(args, "index")?,
            loop_on: args.get("loop").and_then(Value::as_bool),
            volume: args.get("volume").and_then(Value::as_f64),
            smart_duck: args.get("smartDuck").and_then(Value::as_bool),
        },
        other => {
            return Err(IpcError::new(
                codes::E_NOT_FOUND,
                format!("未知命令: {other}"),
            ))
        }
    })
}

/// `hc_core::Event` → IPC `evt`（名字与 payload 按 docs/03 §4.3）。
pub fn event_to_ipc(ev: &Event) -> IpcEvent {
    match ev {
        Event::PlanChanged {
            revision,
            dirty,
            item_count,
        } => IpcEvent::new(
            "PlanChanged",
            json!({"revision": revision, "dirty": dirty, "itemCount": item_count}),
        ),
        Event::StageDoc { doc, seq } => IpcEvent::new("StageDoc", json!({"doc": doc, "seq": seq})),
        Event::CursorChanged {
            item_index,
            page_index,
            section_no,
        } => IpcEvent::new(
            "CursorChanged",
            json!({"itemIndex": item_index, "pageIndex": page_index, "sectionNo": section_no}),
        ),
        Event::DirtyChanged { dirty } => IpcEvent::new("DirtyChanged", json!({"dirty": dirty})),
        Event::TemplatesChanged => IpcEvent::new("TemplatesChanged", json!({})),
        Event::SettingsChanged => IpcEvent::new("SettingsChanged", json!({})),
        Event::SessionsChanged => IpcEvent::new("SessionsChanged", json!({})),
        Event::NoticeChanged(n) => IpcEvent::new(
            "NoticeChanged",
            match n {
                Some(s) => json!({"text": s.text, "until": s.until_ms}),
                None => Value::Null,
            },
        ),
        Event::MediaCmd {
            action,
            target,
            args,
        } => IpcEvent::new(
            "MediaCmd",
            json!({"action": action, "target": target, "args": args}),
        ),
        Event::DisplayCmd { action, monitor } => {
            IpcEvent::new("DisplayCmd", json!({"action": action, "monitor": monitor}))
        }
        Event::DisplayStatus { status } => IpcEvent::new("DisplayStatus", status.clone()),
        Event::VideoCmd { action, value } => {
            IpcEvent::new("VideoCmd", json!({"action": action, "value": value}))
        }
        Event::VideoState { state } => IpcEvent::new("VideoState", state.clone()),
        Event::PrompterChanged => IpcEvent::new("PrompterChanged", json!({})),
        Event::Recovered { from_disk } => {
            IpcEvent::new("Recovered", json!({"from_disk": from_disk}))
        }
        Event::Toast { text, level } => {
            IpcEvent::new("Toast", json!({"text": text, "level": level}))
        }
    }
}

/// W5d 收件箱：`data/inbox/index.json`（与 hc-service `lan.rs` 的 `/api/inbox` 同一份：手机投递 → 这里读）。
fn inbox_read(dir: &std::path::Path) -> Value {
    match std::fs::read(dir.join("inbox/index.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    {
        Some(v) if v.get("items").map(Value::is_array).unwrap_or(false) => v,
        _ => json!({"version": 1, "items": []}),
    }
}

fn inbox_write(dir: &std::path::Path, data: &Value) -> std::io::Result<()> {
    let p = dir.join("inbox/index.json");
    if let Some(par) = p.parent() {
        std::fs::create_dir_all(par)?;
    }
    let mut tmp = p.as_os_str().to_os_string();
    tmp.push(".tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(data).unwrap_or_default())?;
    std::fs::rename(&tmp, &p)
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

fn inbox_strip_ext(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 6 => name[..i].to_string(),
        _ => name.to_string(),
    }
}

/// 收件箱条目对应的“电脑上已接收文件”安全删除：只允许删 data 目录下 inbox 或 uploads/ppt 里的真实文件，
/// 防止索引里的异常路径误删其它文件；返回实际删掉的路径（可能为空，如文字项或文件已不存在）。
fn inbox_delete_entry_files(dir: &std::path::Path, entry: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let root = match dir.canonicalize() {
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

/// UTC ISO 时间（`2026-12-22T05:10:49.724Z`，与 lan.rs `now_iso` 同形；acceptedAt 用）。
fn iso_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs();
    let (days, rem) = ((secs / 86400) as i64, secs % 86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dd = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe as i64 + era * 400 + if m <= 2 { 1 } else { 0 };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y,
        m,
        dd,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        d.subsec_millis()
    )
}

/// `inbox.list` → `{items, unread}`；`inbox.dismiss {id}` 删条目；`inbox.accept {id}` 收下
/// （text → 加文本项；audio/video → 加音频/视频项；ppt/图片/其它只有 note），再标 accepted。
fn inbox_cmd(
    core: &Mutex<AppCore>,
    cmd: &str,
    args: &Value,
) -> Result<(Value, Vec<IpcEvent>), IpcError> {
    let dir = core
        .lock()
        .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?
        .data_root_dir()
        .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
    if cmd == "inbox.list" {
        let data = inbox_read(&dir);
        return Ok((
            json!({"items": data["items"], "unread": inbox_unread(&data)}),
            Vec::new(),
        ));
    }
    if cmd == "inbox.clear" {
        // 清空收件箱：条目清空，并把电脑上已接收的文件（inbox/files、uploads/ppt 内）一起删掉。
        let mut data = inbox_read(&dir);
        let mut removed = 0usize;
        let mut deleted: Vec<String> = Vec::new();
        if let Some(arr) = data.get("items").and_then(Value::as_array) {
            removed = arr.len();
            for it in arr {
                deleted.extend(inbox_delete_entry_files(&dir, it));
            }
        }
        data["items"] = json!([]);
        inbox_write(&dir, &data)
            .map_err(|e| IpcError::new(codes::E_IO, format!("写入收件箱失败：{e}")))?;
        return Ok((
            json!({"ok": true, "removed": removed, "deleted": deleted}),
            Vec::new(),
        ));
    }
    let id = arg_str(args, "id")?;
    let mut data = inbox_read(&dir);
    let found = data["items"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
        })
        .cloned();
    if cmd == "inbox.dismiss" || cmd == "inbox.delete" {
        let Some(entry) = found.clone() else {
            return Err(IpcError::new(codes::E_NOT_FOUND, "找不到这条投递"));
        };
        let deleted = inbox_delete_entry_files(&dir, &entry);
        if let Some(arr) = data.get_mut("items").and_then(Value::as_array_mut) {
            arr.retain(|x| x.get("id").and_then(Value::as_str) != Some(id.as_str()));
        }
        inbox_write(&dir, &data)
            .map_err(|e| IpcError::new(codes::E_IO, format!("写入收件箱失败：{e}")))?;
        return Ok((
            json!({"ok": true, "id": id, "deleted": deleted}),
            Vec::new(),
        ));
    }
    if cmd == "inbox.tempEnd" {
        // 桌面端「不保存直接播放」结束放映：把临时收件条目连同本地副本一起清掉（已保存的不删）。
        let removed = data["items"].as_array_mut().and_then(|arr| {
            let pos = arr
                .iter()
                .position(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()));
            pos.map(|p| arr.remove(p))
        });
        if let Some(it) = removed {
            let saved = it.get("saved").and_then(Value::as_bool).unwrap_or(false);
            if !saved {
                if let Some(f) = it.get("file").and_then(Value::as_str) {
                    if !f.is_empty() {
                        let _ = std::fs::remove_file(f);
                    }
                }
            }
            inbox_write(&dir, &data)
                .map_err(|e| IpcError::new(codes::E_IO, format!("写入收件箱失败：{e}")))?;
        }
        return Ok((json!({"ok": true, "id": id}), Vec::new()));
    }
    let Some(entry) = found else {
        return Err(IpcError::new(codes::E_NOT_FOUND, "找不到这条投递"));
    };
    if entry.get("status").and_then(Value::as_str) == Some("accepted") {
        return Ok((json!({"ok": false, "error": "这条已经收过"}), Vec::new()));
    }
    let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("");
    let file_kind = entry.get("fileKind").and_then(Value::as_str).unwrap_or("");
    let mut events: Vec<IpcEvent> = Vec::new();
    let mut note = String::new();
    let mut saved_path: Option<String> = None;
    if kind == "text" || (kind == "file" && (file_kind == "audio" || file_kind == "video")) {
        let c = if kind == "text" {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("手机投递")
                .to_string();
            let lines: Vec<String> = entry
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .split('\n')
                .filter(|x| !x.is_empty())
                .map(str::to_string)
                .collect();
            Cmd::ItemAddText { name, lines }
        } else {
            let raw = entry.get("name").and_then(Value::as_str).unwrap_or("素材");
            let name = inbox_strip_ext(raw);
            let src = entry
                .get("file")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if file_kind == "audio" {
                Cmd::ItemAddAudio { name, src }
            } else {
                Cmd::ItemAddVideo {
                    name,
                    src,
                    online: false,
                }
            }
        };
        let mut g = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let evs = g
            .dispatch(c)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        let _ = g.write_prompter_state();
        let _ = g.write_live_state();
        events = evs.iter().map(event_to_ipc).collect();
    } else if kind == "file" && file_kind == "ppt" {
        // 保存到电脑：把收件箱里的 PPT 转存到 data/uploads/ppt（长期保留，可反复播放）；
        // 「不保存直接播放」走另外的临时放映路径，不经过这里。
        let src = entry
            .get("file")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let src_path = std::path::PathBuf::from(&src);
        if !src_path.is_file() {
            return Err(IpcError::new(codes::E_NOT_FOUND, "PPT 文件不存在"));
        }
        let dst_dir = dir.join("uploads").join("ppt");
        std::fs::create_dir_all(&dst_dir)
            .map_err(|e| IpcError::new(codes::E_IO, format!("创建保存目录失败：{e}")))?;
        let raw = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("slides.pptx");
        let base = std::path::Path::new(raw)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("slides.pptx");
        let cleaned: String = base
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let dst = dst_dir.join(format!("{ms}-{cleaned}"));
        std::fs::copy(&src_path, &dst)
            .map_err(|e| IpcError::new(codes::E_IO, format!("保存 PPT 失败：{e}")))?;
        let dst_s = dst.to_string_lossy().into_owned();
        let _ = std::fs::remove_file(&src_path);
        saved_path = Some(dst_s.clone());
        note = format!("已保存到电脑：{dst_s}");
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
            it["acceptedAt"] = json!(iso_now());
            if let Some(p) = &saved_path {
                it["saved"] = json!(true);
                it["savedPath"] = json!(p);
                it["file"] = json!(p);
            }
        }
    }
    inbox_write(&dir, &data)
        .map_err(|e| IpcError::new(codes::E_IO, format!("写入收件箱失败：{e}")))?;
    Ok((json!({"ok": true, "id": id, "note": note}), events))
}

// ---------- 收藏（2026-12-28）：独立于场次的收藏夹，存 data/favorites/favorites.json + 每项预览图 ----------

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for b in s.bytes() {
        if b == b'=' {
            break;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= if bits == 0 { 0 } else { (1u32 << bits) - 1 };
        }
    }
    Some(out)
}

fn decode_data_url(s: &str) -> Option<Vec<u8>> {
    let body = s.split_once(',').map(|(_, b)| b).unwrap_or(s);
    b64_decode(body.trim())
}

fn read_fav_doc(root: &std::path::Path) -> Value {
    let p = root.join("favorites").join("favorites.json");
    let mut doc: Value = std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(|v: &Value| v.is_object())
        .unwrap_or_else(|| json!({ "version": 1, "folders": [], "list": [] }));
    if !doc.get("list").is_some_and(Value::is_array) {
        doc["list"] = json!([]);
    }
    if !doc.get("folders").is_some_and(Value::is_array) {
        doc["folders"] = json!([]);
    }
    doc
}

fn fav_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 收藏的有效分组：folderId 指向已存在的文件夹才有效，否则归「未分组」（空串）。
fn fav_folder_of(doc: &Value, entry: &Value) -> String {
    let fid = entry.get("folderId").and_then(Value::as_str).unwrap_or("");
    if fid.is_empty() {
        return String::new();
    }
    let ok = doc
        .get("folders")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|f| f.get("id").and_then(Value::as_str) == Some(fid))
        });
    if ok {
        fid.to_string()
    } else {
        String::new()
    }
}

fn write_fav_doc(root: &std::path::Path, doc: &Value) -> Result<(), IpcError> {
    let dir = root.join("favorites");
    std::fs::create_dir_all(&dir).map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
    let tmp = dir.join("favorites.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(doc).unwrap_or_default())
        .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
    std::fs::rename(&tmp, dir.join("favorites.json"))
        .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
    Ok(())
}

/// 把源节目某一页压成独立的单页文本节目（保留该页渲染出的字块/背景/样式），
/// 这样单页收藏加载到别处、甚至原场次删了也完全一样。
fn snapshot_page_item(it: &PlanItem, p: usize) -> Result<PlanItem, IpcError> {
    let plan = Plan {
        name: it.name().to_string(),
        items: vec![it.clone()],
        ..Default::default()
    };
    let pc = page_content(&plan, 0, p)
        .ok_or_else(|| IpcError::new(codes::E_INVALID, format!("第 {} 页不存在", p + 1)))?;
    let mut f = it.fields.clone();
    for k in [
        "v2Pages",
        "sections",
        "poemSections",
        "verses",
        "blocks",
        "pageTexts",
        "pageImages",
        "ref",
        "songId",
        "songLib",
        "tpl",
        "tplId",
        "tplAt",
        "tplLayout",
        "layout",
        "from",
        "bgCustom",
        "src",
        "online",
        "sub",
        "url",
        "duration",
        "firstLine",
    ] {
        f.remove(k);
    }
    f.insert("type".into(), Value::String("text".into()));
    f.insert("name".into(), Value::String(it.name().to_string()));
    let text = if !pc.lines.is_empty() {
        pc.lines.join("\n")
    } else {
        pc.title.clone().unwrap_or_else(|| it.name().to_string())
    };
    f.insert("lines".into(), json!([text]));
    let blocks = Value::Array(
        pc.blocks
            .iter()
            .filter_map(|b| serde_json::to_value(b).ok())
            .collect(),
    );
    f.insert("pageTextBlocks".into(), json!([blocks]));
    f.insert("pageBgs".into(), json!([pc.bg.clone()]));
    f.insert(
        "pageBgColors".into(),
        json!([pc.bg_color.clone().unwrap_or_default()]),
    );
    f.insert("pageColors".into(), json!([""]));
    let thumb = it
        .get_array("pageBgThumbs")
        .and_then(|a| a.get(p))
        .cloned()
        .unwrap_or(Value::Null);
    f.insert("pageBgThumbs".into(), json!([thumb]));
    f.insert("bg".into(), Value::String(pc.bg));
    if let Some(c) = pc.bg_color {
        f.insert("bgColor".into(), Value::String(c));
    } else {
        f.remove("bgColor");
    }
    Ok(PlanItem { fields: f })
}

fn fav_cmd(
    core: &Mutex<AppCore>,
    cmd: &str,
    args: &Value,
) -> Result<(Value, Vec<IpcEvent>), IpcError> {
    let root = core
        .lock()
        .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?
        .data_root_dir()
        .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
    match cmd {
        "fav.list" => {
            let doc = read_fav_doc(&root);
            Ok((
                json!({
                    "ok": true,
                    "favorites": doc.get("list").cloned().unwrap_or(json!([])),
                    "folders": doc.get("folders").cloned().unwrap_or(json!([])),
                }),
                Vec::new(),
            ))
        }
        "fav.save" => {
            let kind = arg_str(args, "kind").unwrap_or_else(|_| "item".into());
            let detail: String;
            let mut page_count = 1usize;
            let item_count: usize;
            let mut session_id = String::new();
            let mut session_name = String::new();
            let (items, default_name): (Vec<PlanItem>, String) = match kind.as_str() {
                "page" => {
                    let idx = arg_usize(args, "item")?;
                    let page = args.get("page").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let (it, total) = {
                        let g = core
                            .lock()
                            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                        let it = g.plan().item(idx).cloned().ok_or_else(|| {
                            IpcError::new(codes::E_INVALID, "当前没有这个节目，无法收藏")
                        })?;
                        (it.clone(), build_pages(&it).len())
                    };
                    let snap = snapshot_page_item(&it, page)?;
                    detail = format!("第 {} 页（共 {} 页）", page + 1, total.max(1));
                    page_count = 1;
                    item_count = 1;
                    (vec![snap], it.name().to_string())
                }
                "item" => {
                    let idx = arg_usize(args, "item")?;
                    let (it, pages) = {
                        let g = core
                            .lock()
                            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                        let it = g.plan().item(idx).cloned().ok_or_else(|| {
                            IpcError::new(codes::E_INVALID, "当前没有这个节目，无法收藏")
                        })?;
                        let pages = build_pages(&it).len().max(1);
                        (it, pages)
                    };
                    detail = format!("整个节目 · {} 页", pages);
                    page_count = pages;
                    item_count = 1;
                    (vec![it.clone()], it.name().to_string())
                }
                "plan" => {
                    let (plan_items, name) = {
                        let g = core
                            .lock()
                            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                        (g.plan().items.clone(), g.plan().name.clone())
                    };
                    if plan_items.is_empty() {
                        return Err(IpcError::new(
                            codes::E_INVALID,
                            "当前节目单是空的，没有可收藏的内容",
                        ));
                    }
                    item_count = plan_items.len();
                    detail = format!("整个节目单 · {} 项", item_count);
                    (plan_items, name)
                }
                "session" => {
                    let sid = arg_str(args, "sessionId")?;
                    let path = root.join("sessions").join(format!("{sid}.json"));
                    let v: Value = std::fs::read(&path)
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok())
                        .ok_or_else(|| {
                            IpcError::new(codes::E_NOT_FOUND, "找不到这个场次，无法收藏")
                        })?;
                    let plan_val = v.get("plan").cloned().unwrap_or(Value::Null);
                    let parsed: Plan = serde_json::from_value(plan_val).map_err(|e| {
                        IpcError::new(codes::E_INVALID, format!("场次数据不合法：{e}"))
                    })?;
                    if parsed.items.is_empty() {
                        return Err(IpcError::new(
                            codes::E_INVALID,
                            "这个场次是空的，没有可收藏的内容",
                        ));
                    }
                    let nm = v
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    session_id = sid;
                    session_name = nm.clone();
                    item_count = parsed.items.len();
                    detail = format!("整个节目单 · {} 项", item_count);
                    (
                        parsed.items,
                        if nm.is_empty() {
                            parsed.name.clone()
                        } else {
                            nm
                        },
                    )
                }
                other => {
                    return Err(IpcError::new(
                        codes::E_INVALID,
                        format!("未知收藏类型：{other}"),
                    ));
                }
            };
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if default_name.trim().is_empty() {
                        "未命名收藏".into()
                    } else {
                        default_name
                    }
                });
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let id = format!("f{nanos:x}");
            let dir = root.join("favorites").join(&id);
            let mut saved_thumbs: Vec<String> = Vec::new();
            let mut saved_previews: Vec<String> = Vec::new();
            let thumbs: Vec<String> = args
                .get("thumbs")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let previews: Vec<String> = args
                .get("previews")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !thumbs.is_empty() || !previews.is_empty() {
                std::fs::create_dir_all(&dir)
                    .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
            }
            for (i, s) in thumbs.iter().enumerate() {
                if let Some(bytes) = decode_data_url(s) {
                    let p = dir.join(format!("thumb_{i}.jpg"));
                    if std::fs::write(&p, bytes).is_ok() {
                        saved_thumbs.push(p.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
            for (i, s) in previews.iter().enumerate() {
                if let Some(bytes) = decode_data_url(s) {
                    let p = dir.join(format!("prev_{i}.jpg"));
                    if std::fs::write(&p, bytes).is_ok() {
                        saved_previews.push(p.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
            let items_val = Value::Array(
                items
                    .iter()
                    .map(|it| serde_json::to_value(it).unwrap_or(Value::Null))
                    .collect(),
            );
            let created_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let source_session_name = if kind == "session" && !session_name.is_empty() {
                session_name.clone()
            } else {
                args.get("sessionName")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let source = json!({
                "sessionId": args.get("sessionId").and_then(Value::as_str).unwrap_or(""),
                "sessionName": source_session_name,
                "itemIndex": args.get("item").and_then(Value::as_u64).unwrap_or(0),
                "pageIndex": args.get("page").and_then(Value::as_u64).unwrap_or(0),
                "sessionSourceId": session_id,
                "sessionSourceName": session_name,
            });
            let entry = json!({
                "id": id,
                "name": name,
                "kind": kind,
                "detail": detail,
                "createdAt": created_at,
                "pageCount": page_count,
                "itemCount": item_count,
                "folderId": "",
                "source": source,
                "items": items_val,
                "thumbs": saved_thumbs,
                "previews": saved_previews,
            });
            let mut doc = read_fav_doc(&root);
            if let Some(arr) = doc.get_mut("list").and_then(Value::as_array_mut) {
                arr.insert(0, entry.clone());
            }
            write_fav_doc(&root, &doc)?;
            Ok((json!({"ok": true, "favorite": entry}), Vec::new()))
        }
        "fav.rename" => {
            let id = arg_str(args, "id")?;
            let name = arg_str(args, "name")?.trim().to_string();
            if name.is_empty() {
                return Err(IpcError::new(codes::E_INVALID, "收藏名字不能为空"));
            }
            let mut doc = read_fav_doc(&root);
            let mut updated: Option<Value> = None;
            if let Some(arr) = doc.get_mut("list").and_then(Value::as_array_mut) {
                if let Some(e) = arr
                    .iter_mut()
                    .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
                {
                    e["name"] = json!(name);
                    updated = Some(e.clone());
                }
            }
            let fav = updated.ok_or_else(|| IpcError::new(codes::E_NOT_FOUND, "找不到这条收藏"))?;
            write_fav_doc(&root, &doc)?;
            Ok((json!({"ok": true, "favorite": fav}), Vec::new()))
        }
        "fav.move" => {
            let id = arg_str(args, "id")?;
            let dir = arg_str(args, "dir")?;
            let mut doc = read_fav_doc(&root);
            let mut moved = false;
            let mut list = doc
                .get("list")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let pos = list
                .iter()
                .position(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
                .ok_or_else(|| IpcError::new(codes::E_NOT_FOUND, "找不到这条收藏"))?;
            let key = fav_folder_of(&doc, &list[pos]);
            let target = if dir == "up" || dir == "prev" {
                (0..pos)
                    .rev()
                    .find(|&j| fav_folder_of(&doc, &list[j]) == key)
            } else if dir == "down" || dir == "next" {
                ((pos + 1)..list.len()).find(|&j| fav_folder_of(&doc, &list[j]) == key)
            } else {
                return Err(IpcError::new(
                    codes::E_INVALID,
                    format!("未知移动方向：{dir}"),
                ));
            };
            if let Some(j) = target {
                list.swap(pos, j);
                moved = true;
                doc["list"] = Value::Array(list);
                write_fav_doc(&root, &doc)?;
            }
            Ok((json!({"ok": true, "moved": moved}), Vec::new()))
        }
        "fav.setFolder" => {
            let id = arg_str(args, "id")?;
            let folder_id = args
                .get("folderId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let mut doc = read_fav_doc(&root);
            if !folder_id.is_empty() {
                let exists = doc
                    .get("folders")
                    .and_then(Value::as_array)
                    .is_some_and(|a| {
                        a.iter().any(|f| {
                            f.get("id").and_then(Value::as_str) == Some(folder_id.as_str())
                        })
                    });
                if !exists {
                    return Err(IpcError::new(codes::E_NOT_FOUND, "找不到这个文件夹"));
                }
            }
            let mut updated: Option<Value> = None;
            if let Some(arr) = doc.get_mut("list").and_then(Value::as_array_mut) {
                if let Some(e) = arr
                    .iter_mut()
                    .find(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
                {
                    e["folderId"] = json!(folder_id);
                    updated = Some(e.clone());
                }
            }
            let fav = updated.ok_or_else(|| IpcError::new(codes::E_NOT_FOUND, "找不到这条收藏"))?;
            write_fav_doc(&root, &doc)?;
            Ok((json!({"ok": true, "favorite": fav}), Vec::new()))
        }
        // 复制一条收藏（同文件夹、同内容、名字加「副本」），预览图一并复制到新目录
        "fav.copy" => {
            let id = arg_str(args, "id")?;
            let mut doc = read_fav_doc(&root);
            let list = doc
                .get("list")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let src_idx = list
                .iter()
                .position(|x| x.get("id").and_then(Value::as_str) == Some(id.as_str()))
                .ok_or_else(|| IpcError::new(codes::E_NOT_FOUND, "找不到这条收藏"))?;
            let orig = list[src_idx].clone();
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let new_id = format!("f{nanos:x}");
            let old_id = orig
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let old_dir = root.join("favorites").join(&old_id);
            let new_dir = root.join("favorites").join(&new_id);
            let mut new_entry = orig.clone();
            new_entry["id"] = json!(new_id);
            let base_name = orig
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("未命名收藏")
                .trim()
                .to_string();
            new_entry["name"] = json!(format!(
                "{} 副本",
                if base_name.is_empty() {
                    "未命名收藏"
                } else {
                    base_name.as_str()
                }
            ));
            new_entry["createdAt"] = json!(fav_now_ms());
            new_entry["folderId"] = json!(fav_folder_of(&doc, &orig));
            for (key, prefix) in [("thumbs", "thumb"), ("previews", "prev")] {
                let mut out: Vec<Value> = Vec::new();
                if let Some(arr) = orig.get(key).and_then(Value::as_array) {
                    for (i, v) in arr.iter().enumerate() {
                        let s = v.as_str().unwrap_or("");
                        if s.is_empty() {
                            out.push(Value::String(String::new()));
                            continue;
                        }
                        let fname = format!("{prefix}_{i}.jpg");
                        let sp = old_dir.join(&fname);
                        if sp.is_file() {
                            std::fs::create_dir_all(&new_dir)
                                .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
                            let dp = new_dir.join(&fname);
                            std::fs::copy(&sp, &dp)
                                .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
                            out.push(json!(dp.to_string_lossy().replace('\\', "/")));
                        } else {
                            out.push(Value::String(s.to_string()));
                        }
                    }
                }
                new_entry[key] = Value::Array(out);
            }
            if let Some(arr) = doc.get_mut("list").and_then(Value::as_array_mut) {
                arr.insert(src_idx + 1, new_entry.clone());
            }
            write_fav_doc(&root, &doc)?;
            Ok((json!({"ok": true, "favorite": new_entry}), Vec::new()))
        }
        "fav.folder.create" => {
            let name = arg_str(args, "name")?.trim().to_string();
            if name.is_empty() {
                return Err(IpcError::new(codes::E_INVALID, "文件夹名字不能为空"));
            }
            let mut doc = read_fav_doc(&root);
            let dup = doc
                .get("folders")
                .and_then(Value::as_array)
                .is_some_and(|a| {
                    a.iter()
                        .any(|f| f.get("name").and_then(Value::as_str) == Some(name.as_str()))
                });
            if dup {
                return Err(IpcError::new(
                    codes::E_INVALID,
                    format!("已有同名文件夹「{name}」"),
                ));
            }
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let folder = json!({
                "id": format!("d{nanos:x}"),
                "name": name,
                "createdAt": fav_now_ms(),
            });
            if let Some(arr) = doc.get_mut("folders").and_then(Value::as_array_mut) {
                arr.push(folder.clone());
            }
            write_fav_doc(&root, &doc)?;
            Ok((json!({"ok": true, "folder": folder}), Vec::new()))
        }
        "fav.folder.rename" => {
            let id = arg_str(args, "id")?;
            let name = arg_str(args, "name")?.trim().to_string();
            if name.is_empty() {
                return Err(IpcError::new(codes::E_INVALID, "文件夹名字不能为空"));
            }
            let mut doc = read_fav_doc(&root);
            let dup = doc
                .get("folders")
                .and_then(Value::as_array)
                .is_some_and(|a| {
                    a.iter().any(|f| {
                        f.get("id").and_then(Value::as_str) != Some(id.as_str())
                            && f.get("name").and_then(Value::as_str) == Some(name.as_str())
                    })
                });
            if dup {
                return Err(IpcError::new(
                    codes::E_INVALID,
                    format!("已有同名文件夹「{name}」"),
                ));
            }
            let mut updated: Option<Value> = None;
            if let Some(arr) = doc.get_mut("folders").and_then(Value::as_array_mut) {
                if let Some(f) = arr
                    .iter_mut()
                    .find(|f| f.get("id").and_then(Value::as_str) == Some(id.as_str()))
                {
                    f["name"] = json!(name);
                    updated = Some(f.clone());
                }
            }
            let folder =
                updated.ok_or_else(|| IpcError::new(codes::E_NOT_FOUND, "找不到这个文件夹"))?;
            write_fav_doc(&root, &doc)?;
            Ok((json!({"ok": true, "folder": folder}), Vec::new()))
        }
        "fav.folder.delete" => {
            let id = arg_str(args, "id")?;
            let mut doc = read_fav_doc(&root);
            let mut found = false;
            if let Some(arr) = doc.get_mut("folders").and_then(Value::as_array_mut) {
                let before = arr.len();
                arr.retain(|f| f.get("id").and_then(Value::as_str) != Some(id.as_str()));
                found = arr.len() != before;
            }
            if !found {
                return Err(IpcError::new(codes::E_NOT_FOUND, "找不到这个文件夹"));
            }
            let mut moved = 0usize;
            if let Some(arr) = doc.get_mut("list").and_then(Value::as_array_mut) {
                for e in arr.iter_mut() {
                    if e.get("folderId").and_then(Value::as_str) == Some(id.as_str()) {
                        e["folderId"] = json!("");
                        moved += 1;
                    }
                }
            }
            write_fav_doc(&root, &doc)?;
            Ok((json!({"ok": true, "moved": moved}), Vec::new()))
        }
        "fav.folder.move" => {
            let id = arg_str(args, "id")?;
            let dir = arg_str(args, "dir")?;
            let mut doc = read_fav_doc(&root);
            let mut moved = false;
            if let Some(arr) = doc.get_mut("folders").and_then(Value::as_array_mut) {
                let pos = arr
                    .iter()
                    .position(|f| f.get("id").and_then(Value::as_str) == Some(id.as_str()))
                    .ok_or_else(|| IpcError::new(codes::E_NOT_FOUND, "找不到这个文件夹"))?;
                let target = if dir == "up" || dir == "prev" {
                    if pos > 0 {
                        Some(pos - 1)
                    } else {
                        None
                    }
                } else if dir == "down" || dir == "next" {
                    if pos + 1 < arr.len() {
                        Some(pos + 1)
                    } else {
                        None
                    }
                } else {
                    return Err(IpcError::new(
                        codes::E_INVALID,
                        format!("未知移动方向：{dir}"),
                    ));
                };
                if let Some(j) = target {
                    arr.swap(pos, j);
                    moved = true;
                }
            }
            if moved {
                write_fav_doc(&root, &doc)?;
            }
            Ok((json!({"ok": true, "moved": moved}), Vec::new()))
        }
        "fav.delete" => {
            let id = arg_str(args, "id")?;
            let mut doc = read_fav_doc(&root);
            let mut found = false;
            if let Some(arr) = doc.get_mut("list").and_then(Value::as_array_mut) {
                let before = arr.len();
                arr.retain(|x| x.get("id").and_then(Value::as_str) != Some(id.as_str()));
                found = arr.len() != before;
            }
            write_fav_doc(&root, &doc)?;
            let dir = root.join("favorites").join(&id);
            if found && dir.is_dir() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            Ok((json!({"ok": true, "deleted": found}), Vec::new()))
        }
        _ => Err(IpcError::new(
            codes::E_NOT_FOUND,
            format!("未知收藏命令：{cmd}"),
        )),
    }
}

pub fn handle(
    core: &Mutex<AppCore>,
    cmd: &str,
    args: &Value,
    restored: bool,
) -> Result<(Value, Vec<IpcEvent>), IpcError> {
    if cmd.starts_with("fav.") {
        return fav_cmd(core, cmd, args);
    }
    // P8-1 第二刀：旧 83 函数名兼容层（读命令/调试类/常用旧名先走这里）
    if let Some(r) = legacy_compat(core, cmd, args) {
        return r;
    }
    if cmd == "inbox.list"
        || cmd == "inbox.accept"
        || cmd == "inbox.dismiss"
        || cmd == "inbox.delete"
        || cmd == "inbox.clear"
        || cmd == "inbox.tempEnd"
    {
        return inbox_cmd(core, cmd, args);
    }
    if cmd == "lan.info" {
        // W5e 手机一码（6.3 app/ipc/lan.js lan:info）：读 hc-service 落盘的 data/lan.json（host/port）→ 6 条短链
        let dir = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?
            .data_root_dir()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        let lan: Value = std::fs::read(dir.join("lan.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null);
        let ip = lan
            .get("host")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let port = lan.get("port").and_then(Value::as_u64).unwrap_or(0);
        if ip.is_empty() || port == 0 {
            return Ok((
                json!({"ok": false, "error": "没找到局域网地址：请先连上 Wi-Fi 或网线"}),
                Vec::new(),
            ));
        }
        let roles = [
            (
                "full",
                "/m",
                "全部功能",
                "翻页 + 上传 + 状态，一台手机全搞定",
            ),
            (
                "pptInbox",
                "/mi",
                "PPT到收件箱",
                "手机选 PPT，发到电脑收件箱",
            ),
            (
                "pptPlay",
                "/mr",
                "PPT不到收件箱",
                "选 PPT 立即放映，不保存到电脑",
            ),
            ("upload", "/mu", "上传", "视频 / 音乐 / 图片 / PPT 传到电脑"),
            ("page", "/mp", "只翻页", "两个大按钮，上翻 / 下翻"),
            ("program", "/ml", "节目单", "扫码查看节目单，纯展示"),
        ];
        let links: Vec<Value> = roles
            .iter()
            .map(|(key, path, label, hint)| {
                json!({
                    "key": key, "path": path, "label": label, "hint": hint,
                    "url": format!("http://{ip}:{port}{path}")
                })
            })
            .collect();
        return Ok((
            json!({"ok": true, "ip": ip, "port": port, "links": links}),
            Vec::new(),
        ));
    }
    if cmd == "lan.notify" {
        // 电脑端 → 扫码手机提醒：写 data/phone-notice.json，手机页 /api/phone/notice 轮询显示顶部提醒。
        let text = arg_str(args, "text").unwrap_or_default().trim().to_string();
        if text.is_empty() {
            return Err(IpcError::new(codes::E_INVALID, "提醒内容不能为空"));
        }
        if text.chars().count() > 200 {
            return Err(IpcError::new(codes::E_INVALID, "提醒内容最多 200 字"));
        }
        let dir = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?
            .data_root_dir()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let id = format!("pn-{now}-{}", std::process::id());
        let doc = json!({"id": id, "text": text, "ts": now});
        let path = dir.join("phone-notice.json");
        let tmp = dir.join(format!("phone-notice.json.tmp-{}", std::process::id()));
        std::fs::write(&tmp, doc.to_string())
            .map_err(|e| IpcError::new(codes::E_IO, format!("写手机提醒失败: {e}")))?;
        std::fs::rename(&tmp, &path)
            .map_err(|e| IpcError::new(codes::E_IO, format!("保存手机提醒失败: {e}")))?;
        // 双向聊天记录：电脑发出的每条提醒同步追加一行到 phone-chat.jsonl，手机回复也写同一文件
        let chat_msg = json!({"id": id, "from": "pc", "text": text, "ts": now});
        let chat_path = dir.join("phone-chat.jsonl");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&chat_path)
        {
            use std::io::Write;
            let _ = writeln!(f, "{chat_msg}");
        }
        return Ok((
            json!({"ok": true, "notice": doc, "message": chat_msg}),
            Vec::new(),
        ));
    }
    if cmd == "lan.chat" {
        // 电脑 ↔ 手机聊天记录（读 phone-chat.jsonl；兼容旧 phone-notice.json 作为第一条电脑消息）
        let dir = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?
            .data_root_dir()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        let mut messages: Vec<Value> = Vec::new();
        if let Ok(text) = std::fs::read_to_string(dir.join("phone-chat.jsonl")) {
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
                        messages.push(v);
                    }
                }
            }
        }
        if messages.is_empty() {
            if let Ok(b) = std::fs::read(dir.join("phone-notice.json")) {
                if let Ok(n) = serde_json::from_slice::<Value>(&b) {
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
                        messages.push(json!({
                            "id": n["id"],
                            "from": "pc",
                            "text": n["text"],
                            "ts": n.get("ts").cloned().unwrap_or(json!(0)),
                        }));
                    }
                }
            }
        }
        let skip = messages.len().saturating_sub(100);
        let messages: Vec<Value> = messages[skip..].to_vec();
        return Ok((json!({"ok": true, "messages": messages}), Vec::new()));
    }
    if cmd == "prompter.setAudience" {
        // W8b-2 提词器 青年/中老年（6.3 hcEvents.prompterUpdate({audience})）：改 data/prompter-state.json 的 audience。
        // core 自己的 write_prompter_state 会保留旧文件里的 audience，LAN 提词页 /api/state 读它。
        let aud_arg = arg_str(args, "audience").unwrap_or_default();
        let aud: &str = if aud_arg == "elder" { "elder" } else { "youth" };
        let dir = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?
            .data_root_dir()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        let path = dir.join("prompter-state.json");
        let mut doc: Value = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        if let Some(o) = doc.as_object_mut() {
            o.insert("audience".into(), json!(aud));
        }
        let tmp = dir.join(format!("prompter-state.json.tmp-{}", std::process::id()));
        std::fs::write(&tmp, doc.to_string())
            .map_err(|e| IpcError::new(codes::E_IO, format!("写 prompter-state 失败: {e}")))?;
        std::fs::rename(&tmp, &path)
            .map_err(|e| IpcError::new(codes::E_IO, format!("rename prompter-state 失败: {e}")))?;
        return Ok((json!({"ok": true, "audience": aud}), Vec::new()));
    }
    if cmd == "programBg.get" {
        // 节目单（扫码纯展示页）背景设置：data/program-bg.json；缺省 = 跟随投影背景。
        let dir = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?
            .data_root_dir()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        let saved: Value = std::fs::read(dir.join("program-bg.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        let mode = match saved
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("follow")
        {
            "custom" => "custom",
            "none" => "none",
            _ => "follow",
        };
        let dim = saved
            .get("dim")
            .and_then(Value::as_f64)
            .unwrap_or(0.42)
            .clamp(0.0, 0.92);
        let blur = saved
            .get("blur")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 20.0);
        let bg_color = saved
            .get("bgColor")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| {
                (s.len() == 4 || s.len() == 7)
                    && s.starts_with('#')
                    && s[1..].chars().all(|c| c.is_ascii_hexdigit())
            })
            .unwrap_or_else(|| "#0b1220".to_string());
        let path = saved
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let version = saved.get("version").and_then(Value::as_i64).unwrap_or(0);
        return Ok((
            json!({"ok": true, "config": {
                "mode": mode, "path": path, "dim": dim, "blur": blur,
                "bgColor": bg_color, "version": version
            }}),
            Vec::new(),
        ));
    }
    if cmd == "programBg.set" {
        // 保存节目单背景：右栏 / 互联右键 → 设置节目单背景。mode: follow(跟投影)/custom(自定义图片)/none(纯色底)。
        let c = args.get("config").cloned().unwrap_or_else(|| args.clone());
        let dir = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?
            .data_root_dir()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        let mode = match c.get("mode").and_then(Value::as_str).unwrap_or("follow") {
            "custom" => "custom",
            "none" => "none",
            _ => "follow",
        };
        let dim = c
            .get("dim")
            .and_then(Value::as_f64)
            .unwrap_or(0.42)
            .clamp(0.0, 0.92);
        let blur = c
            .get("blur")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .clamp(0.0, 20.0);
        let bg_color = c
            .get("bgColor")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| {
                (s.len() == 4 || s.len() == 7)
                    && s.starts_with('#')
                    && s[1..].chars().all(|c| c.is_ascii_hexdigit())
            })
            .unwrap_or_else(|| "#0b1220".to_string());
        let path = c
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .replace('\\', "/");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let doc = json!({
            "mode": mode, "path": path, "dim": dim, "blur": blur,
            "bgColor": bg_color, "version": now
        });
        let target = dir.join("program-bg.json");
        let tmp = dir.join(format!("program-bg.json.tmp-{}", std::process::id()));
        std::fs::write(&tmp, doc.to_string())
            .map_err(|e| IpcError::new(codes::E_IO, format!("写节目单背景失败: {e}")))?;
        std::fs::rename(&tmp, &target)
            .map_err(|e| IpcError::new(codes::E_IO, format!("保存节目单背景失败: {e}")))?;
        return Ok((json!({"ok": true, "config": doc}), Vec::new()));
    }
    if cmd == "supervisor.status" {
        // supervisor 每秒落盘的 runtime.json：core_addr / children / restarts / supervisor_pid
        let p = hc_base::session::runtime_json_path();
        let raw = std::fs::read(&p).map_err(|e| {
            IpcError::new(
                codes::E_NOT_FOUND,
                format!("supervisor 未运行或状态不可用: {e}"),
            )
        })?;
        let v: Value = serde_json::from_slice(&raw)
            .map_err(|e| IpcError::new(codes::E_IO, format!("runtime.json 解析失败: {e}")))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "sessions.list" || cmd == "session.list" {
        // 首页场次卡片：`sessions/index.json` 的 {current, list:[{id,name,at,count,thumb,src}]}（P7-3）
        // P0-5：有封面的场次补 `thumbFile`（绝对路径，给前端 convertFileSrc 显示）。
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let mut v = serde_json::to_value(c.sessions())
            .map_err(|e| IpcError::new(codes::E_INTERNAL, format!("sessions 序列化失败: {e}")))?;
        let sess_root = c.data_root_dir().unwrap_or_default().join("sessions");
        if let Some(list) = v.get_mut("list").and_then(Value::as_array_mut) {
            for m in list {
                let thumb = m
                    .get("thumb")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !thumb.is_empty() && !thumb.contains("..") {
                    let p = sess_root.join(&thumb);
                    if p.is_file() {
                        if let Some(o) = m.as_object_mut() {
                            o.insert(
                                "thumbFile".into(),
                                json!(p.to_string_lossy().replace('\\', "/")),
                            );
                        }
                    }
                }
            }
        }
        return Ok((v, Vec::new()));
    }
    if cmd == "session.setCover" {
        // P0-5：封面图片路径 → 居中裁 16:9 → 800×450 JPEG(85) 写 sessions/thumbs/<id>.jpg
        let id = arg_str(args, "id")?;
        let path = arg_str(args, "path")?;
        let jpg = cover_jpeg_from_path(std::path::Path::new(&path))
            .map_err(|e| IpcError::new(codes::E_INVALID, format!("封面图片处理失败：{e}")))?;
        let mut c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let out = c
            .set_session_cover_jpeg(&id, &jpg)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        return Ok((out, vec![IpcEvent::new("SessionsChanged", json!(null))]));
    }
    if cmd == "session.clearCover" {
        let id = arg_str(args, "id")?;
        let mut c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let out = c
            .clear_session_cover(&id)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        return Ok((out, vec![IpcEvent::new("SessionsChanged", json!(null))]));
    }
    if cmd == "search.global" {
        // UI 1:1 首页全局搜索：场次名 / 节目名 / 页面正文（跨全部场次文件）
        let q = arg_str(args, "q").unwrap_or_default();
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        return Ok((c.global_search(&q, 300), Vec::new()));
    }
    if cmd == "state" {
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let mut st = c.state_summary();
        // P8-5：每次拉快照也确保 prompter-state.json / live-state.json 存在且与 core 同步（LAN 服务读它们）
        let _ = c.write_prompter_state();
        let _ = c.write_live_state();
        if restored {
            if let Some(o) = st.as_object_mut() {
                o.insert("recovered".into(), json!(true));
            }
        }
        return Ok((st, Vec::new()));
    }
    if cmd == "display.snapshot" {
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        return Ok((c.display_snapshot(), Vec::new()));
    }
    if cmd == "display.view" {
        // B3：投影窗瘦快照（当前项 + settings + seq），避免每事件传 470KB 整份 plan
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        return Ok((c.display_view(), Vec::new()));
    }
    if cmd == "display.status" {
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        return Ok((c.display_status(), Vec::new()));
    }
    if cmd == "display.ack" {
        // B4：DisplayAck —— 投影窗回报已显示 seq/实际 open/monitor/size → core 广播 DisplayStatus
        let mut c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let status = c.display_ack(args);
        return Ok((status.clone(), vec![IpcEvent::new("DisplayStatus", status)]));
    }
    if cmd == "projection.lease"
        || cmd == "projection.leaseAcquire"
        || cmd == "projection.leaseRelease"
        || cmd == "projection.leaseTakeover"
    {
        let mut c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let owner = arg_str(args, "owner").unwrap_or_default();
        let v = match cmd {
            "projection.lease" => c.proj_lease_snapshot(),
            "projection.leaseAcquire" => {
                let ttl = args.get("ttl").and_then(Value::as_i64).unwrap_or(15000);
                c.proj_lease_acquire(&owner, ttl)
            }
            "projection.leaseRelease" => c.proj_lease_release(&owner),
            _ => c.proj_lease_takeover(&owner),
        };
        return Ok((v, Vec::new()));
    }
    if cmd == "media.state" {
        // media-svc 崩溃重启后靠它恢复；界面/API 查当前媒体状态也走它（P6-4）
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        return Ok((json!({ "state": c.media_state() }), Vec::new()));
    }
    if cmd == "tpl.list" {
        // 模板清单（可按 kind 过滤）：`tpl.list {kind?}` → [Template...]
        let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let list: Vec<Value> = c
            .templates()
            .iter()
            .filter(|t| kind.is_empty() || t.kind == kind)
            .filter_map(|t| serde_json::to_value(t).ok())
            .collect();
        return Ok((Value::Array(list), Vec::new()));
    }
    if cmd == "combo.list" {
        // P7-10 组合窗：已存组合清单 → `[{name, sections:[...]}]`
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .list_combos()
            .map_err(|e| IpcError::new(codes::E_INTERNAL, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "songs.search" {
        // P7-9 诗歌本窗：搜歌库（按空格分词，全部词命中才算；q 空=全部）→ `[{name, sections:[{label,lines}]}]`
        // W9b：`byName`（默认 true，按歌名找）/ `withLyric`（默认 true，包括歌词）—— 诗歌本搜索 chips 的「歌名」「包括歌词」
        let q = args
            .get("q")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let by_name = args.get("byName").and_then(Value::as_bool).unwrap_or(true);
        let with_lyric = args
            .get("withLyric")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let tokens: Vec<&str> = q.split_whitespace().collect();
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let songs = c
            .list_songs()
            .map_err(|e| IpcError::new(codes::E_INTERNAL, e.to_string()))?;
        let hit = |s: &hc_model::library::Song| -> bool {
            if tokens.is_empty() {
                return true;
            }
            tokens.iter().all(|t| {
                let name_hit = by_name && s.name.to_lowercase().contains(t);
                let lyric_hit = with_lyric
                    && s.sections
                        .iter()
                        .any(|sec| sec.lines.iter().any(|l| l.to_lowercase().contains(t)));
                name_hit || lyric_hit
            })
        };
        let list: Vec<Value> = songs
            .iter()
            .filter(|s| hit(s))
            .map(|s| {
                let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
                if let Some(o) = v.as_object_mut() {
                    o.entry("lib".to_string())
                        .or_insert_with(|| json!("内置歌库"));
                }
                v
            })
            .collect();
        // P0-3：把「我的歌库」（含自建歌库）一起搜出来，带 lib（歌库名）与 my:true。
        let mut list = list;
        if let Ok(my) = c.mylib() {
            if let Some(arr) = my.get("songs").and_then(Value::as_array) {
                for s in arr {
                    let name = s.get("name").and_then(Value::as_str).unwrap_or("");
                    let ok = tokens.is_empty()
                        || tokens.iter().all(|t| {
                            let name_hit = by_name && name.to_lowercase().contains(t);
                            let lyric_hit = with_lyric
                                && s.get("sections")
                                    .and_then(Value::as_array)
                                    .map(|secs| {
                                        secs.iter().any(|sec| {
                                            sec.get("lines")
                                                .and_then(Value::as_array)
                                                .map(|ls| {
                                                    ls.iter().any(|l| {
                                                        l.as_str()
                                                            .unwrap_or("")
                                                            .to_lowercase()
                                                            .contains(t)
                                                    })
                                                })
                                                .unwrap_or(false)
                                        })
                                    })
                                    .unwrap_or(false);
                            name_hit || lyric_hit
                        });
                    if ok {
                        let mut v = s.clone();
                        if let Some(o) = v.as_object_mut() {
                            if o.get("lib")
                                .and_then(Value::as_str)
                                .filter(|x| !x.is_empty())
                                .is_none()
                            {
                                o.insert("lib".into(), json!("默认歌库"));
                            }
                            o.insert("my".into(), json!(true));
                        }
                        list.push(v);
                    }
                }
            }
        }
        // A7（W9c）：`hant`（默认 true）= 6.3「繁体」chip —— 大歌库（含 zh-hant 繁体版）也一起搜；结果带 `sl:true`
        let hant = args.get("hant").and_then(Value::as_bool).unwrap_or(true);
        if hant && !tokens.is_empty() {
            let toks: Vec<String> = tokens.iter().map(|t| t.to_string()).collect();
            let extra = c.songlib_search(&toks, by_name, with_lyric, hant, 200);
            let have: std::collections::HashSet<String> = list
                .iter()
                .filter_map(|s| s.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect();
            for e in extra {
                let nm = e
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !have.contains(&nm) {
                    list.push(e);
                }
            }
        }
        return Ok((Value::Array(list), Vec::new()));
    }
    if cmd == "songs.list" {
        // P7-10 拼接窗：歌库清单 → `[{name, sections:N}]`（只回名字与段数，不带正文）
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let songs = c
            .list_songs()
            .map_err(|e| IpcError::new(codes::E_INTERNAL, e.to_string()))?;
        let list: Vec<Value> = songs
            .iter()
            .map(|s| json!({"name": s.name, "sections": s.sections.len()}))
            .collect();
        return Ok((Value::Array(list), Vec::new()));
    }
    if cmd == "bible.books" {
        // P7-9B 圣经窗：书卷清单 → `[{id,name,abb,chapters}]`
        let mut c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let books = c
            .bible_books()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        let list: Vec<Value> = books
            .iter()
            .map(|b| serde_json::to_value(b).unwrap_or(Value::Null))
            .collect();
        return Ok((Value::Array(list), Vec::new()));
    }
    if cmd == "bible.chapter" {
        // P7-9B：取某书某章 → `{book, ch, verses: [[v, t], ...]}`
        let book = arg_str(args, "book")?;
        let ch = args.get("ch").and_then(Value::as_u64).unwrap_or(1) as u32;
        let mut c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let verses = c
            .bible_chapter(&book, ch)
            .map_err(|e| IpcError::new(codes::E_NOT_FOUND, e.to_string()))?;
        let name = c
            .bible_books()
            .ok()
            .and_then(|bs| {
                bs.into_iter()
                    .find(|b| b.name == book || b.abb == book)
                    .map(|b| b.name)
            })
            .unwrap_or(book);
        let vj: Vec<Value> = verses.iter().map(|(v, t)| json!([v, t])).collect();
        return Ok((json!({"book": name, "ch": ch, "verses": vj}), Vec::new()));
    }
    if cmd == "bible.search" {
        // P7-9C 圣经速查：关键词搜经文 → `[{book, ch, v, t}]`（limit 默认 50，最多 200）
        let kw = arg_str(args, "kw")?;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(50)
            .clamp(1, 200) as usize;
        let mut c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let hits = c
            .bible_search(&kw, limit)
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        let list: Vec<Value> = hits
            .iter()
            .map(|h| json!({"book": h.book, "ch": h.ch, "v": h.v, "t": h.t}))
            .collect();
        return Ok((Value::Array(list), Vec::new()));
    }
    if cmd == "bible.resolve" {
        // P7-9C：引用解析（创1:1-3 / 约3:16 / 诗23 / 犹1）→ `{book_id, book, ch1, v1, ch2, v2, whole, text, entries:[{ch,v,t}]}`
        let r = arg_str(args, "ref")?;
        let mut c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let rf = c
            .bible_resolve(&r)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        let entries: Vec<Value> = rf
            .entries
            .iter()
            .map(|e| json!({"ch": e.ch, "v": e.v, "t": e.t}))
            .collect();
        return Ok((
            json!({
                "book_id": rf.book_id,
                "book": rf.book,
                "ch1": rf.ch1,
                "v1": rf.v1,
                "ch2": rf.ch2,
                "v2": rf.v2,
                "whole": rf.whole,
                "text": rf.text,
                "entries": entries,
            }),
            Vec::new(),
        ));
    }
    if cmd == "bgs.list" {
        // P7-9D 背景·素材窗：背景库登记表原样返回 `{version, root, items:[{id,name,file,thumb,muted,bytes,…}]}`
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .backgrounds_registry()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "fonts.list" {
        // P9-2：字体清单改走 hc_library::fonts::list（系统兜底 + _fonts_meta.json / 目录扫描）
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        return Ok((c.fonts_list(), Vec::new()));
    }
    if cmd == "fonts.saveOne" || cmd == "fonts:saveOne" {
        // B7：导出单个字体到调用方弹框选定的 dest 路径
        let file = arg_str(args, "file")?;
        let dest = args
            .get("dest")
            .or_else(|| args.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .fonts_export_one(&file, dest)
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "fonts.savePack" || cmd == "fonts:savePack" {
        // B7：整套字体包.zip（含 _fonts_meta.json）写到 dest
        let dest = args
            .get("dest")
            .or_else(|| args.get("path"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .fonts_export_pack(dest)
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "fonts.openFolder" || cmd == "fonts:openFolder" {
        // B7 / I7：打开字体目录
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let dir = c.fonts_root_dir();
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(target_os = "windows")]
        {
            let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
        }
        return Ok((
            json!({"ok": true, "path": dir.to_string_lossy()}),
            Vec::new(),
        ));
    }
    if cmd == "materials.load" || cmd == "materials:load" {
        // B6：素材库整份目录（data/materials.json）
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .materials_catalog()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "materials.setRoots" || cmd == "materials:setRoots" || cmd == "materials.setroots" {
        // 设置素材库扫描文件夹（视频/图片）；只写 roots，不改本机文件，随后由前端触发 materials.scan
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .materials_set_roots(args)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    // T01：`materials.scan` 已在 serve_conn 层异步拦截（返回「已排队」，不在此同步执行）。
    if cmd == "materials.setGroup" || cmd == "materials.setgroup" || cmd == "materials:setgroup" {
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .materials_set_group(args)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "materials.remove" || cmd == "materials:remove" {
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .materials_remove(args)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "materials.reorder" || cmd == "materials:reorder" {
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .materials_reorder(args)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "materials.layout" || cmd == "materials:layout" {
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .materials_layout(args)
            .map_err(|e| IpcError::new(codes::E_INVALID, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "media.localList" {
        // P7-11B 媒体窗：本机媒体库 → `{version, music:[{id,name,path,at}], video:[...]}`
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let v = c
            .local_media()
            .map_err(|e| IpcError::new(codes::E_IO, e.to_string()))?;
        return Ok((v, Vec::new()));
    }
    if cmd == "style.get" {
        // 取样式：`style.get {item?, target?}` → style 对象（缺省当前项 + body）
        let c = core
            .lock()
            .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
        let item = match args.get("item").and_then(Value::as_u64) {
            Some(n) => n as usize,
            None => c.cursor().0,
        };
        let field = match style_target_arg(args)? {
            hc_core::StyleTarget::Body => "style",
            hc_core::StyleTarget::Title => "titleStyle",
        };
        let v = c
            .plan()
            .item(item)
            .and_then(|it| it.get(field).cloned())
            .unwrap_or(Value::Null);
        return Ok((v, Vec::new()));
    }
    // style.set / style.reset（旧版形状：`{item?, target?, patch}`，item 缺省 = 当前项）
    let pre: Option<Cmd> = if cmd == "style.set" || cmd == "style.reset" {
        let target = style_target_arg(args)?;
        let item = match args.get("item").and_then(Value::as_u64) {
            Some(n) => n as usize,
            None => {
                let g = core
                    .lock()
                    .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
                g.cursor().0
            }
        };
        if cmd == "style.set" {
            let patch = args
                .get("patch")
                .or_else(|| args.get("style"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let style: Style = serde_json::from_value(patch)
                .map_err(|e| IpcError::new(codes::E_INVALID, format!("patch 解析失败: {e}")))?;
            Some(Cmd::StyleSet {
                item,
                target,
                style,
            })
        } else {
            Some(Cmd::StyleReset { item, target })
        }
    } else {
        None
    };
    let c = match pre {
        Some(c) => c,
        None => match map_cmd(cmd, args) {
            Ok(c) => c,
            Err(e) if e.code == codes::E_NOT_FOUND && LEGACY_API_NAMES.contains(&cmd) => {
                return Err(IpcError::new(
                    codes::E_NOT_SUPPORTED,
                    format!("旧 API 函数尚未迁移：{cmd}（P8-1 逐项对位中）"),
                ));
            }
            Err(e) => return Err(e),
        },
    };
    let mut guard = core
        .lock()
        .map_err(|_| IpcError::new(codes::E_INTERNAL, "core 锁损坏"))?;
    match guard.dispatch(c) {
        Ok(events) => {
            // P8-5：任何改变核心状态的命令成功后，把提词器状态与投屏 live 帧推到 data/*.json
            let _ = guard.write_prompter_state();
            let _ = guard.write_live_state();
            let ipc_events: Vec<IpcEvent> = events.iter().map(event_to_ipc).collect();
            let names: Vec<String> = ipc_events.iter().map(|e| e.name.clone()).collect();
            let result = json!({"ok": true, "events": names, "state": guard.state_summary()});
            Ok((result, ipc_events))
        }
        Err(e) => Err(IpcError::new(codes::E_INVALID, e.to_string())),
    }
}

async fn serve_conn(
    srv: Arc<IpcServer>,
    mut conn: hc_ipc::ServerConn,
    core: Arc<Mutex<AppCore>>,
    restarted: bool,
) {
    let mut recovered_sent = false;
    while let Ok(Some(inc)) = conn.recv().await {
        let cmd = inc.req.cmd.clone();
        let args = inc.req.args.clone();
        let is_state = cmd == "state";
        // T01：素材扫描/缩略图三命令在 IO 层拦截，不占 spawn_blocking 与 core 长锁
        let r = if cmd == "materials.scan" || cmd == "materials:scan" {
            materials_scan_cmd(core.clone(), srv.clone(), args.clone())
        } else if cmd == "materials.status" || cmd == "materials:status" {
            Ok((
                json!({"ok": true, "status": materials_snapshot_status()}),
                Vec::new(),
            ))
        } else if cmd == "materials.ensureThumbs"
            || cmd == "materials:ensurethumbs"
            || cmd == "materials:ensure-thumbs"
        {
            materials_ensure_cmd(core.clone(), srv.clone(), args.clone())
        } else {
            let c = core.clone();
            let srv_job = srv.clone();
            // dispatch 是同步状态机：放 blocking 池，避免大节目单卡住 IO 线程
            tokio::task::spawn_blocking(move || {
                TRANSFER_SRV.with(|cell| *cell.borrow_mut() = Some(srv_job));
                let out = handle(&c, &cmd, &args, restarted);
                TRANSFER_SRV.with(|cell| *cell.borrow_mut() = None);
                out
            })
            .await
            .unwrap_or_else(|e| Err(IpcError::new(codes::E_INTERNAL, format!("dispatch: {e}"))))
        };
        match r {
            Ok((result, events)) => {
                inc.responder.ok(result);
                for ev in events {
                    srv.broadcast(&ev);
                }
            }
            Err(e) => inc.responder.err(e),
        }
        // core 是 supervisor 重启拉起的：客户端重连后先 call("state") 拉快照，
        // 紧接着补一条 Recovered 事件（docs/03 §4.3）
        if restarted && !recovered_sent && is_state {
            recovered_sent = true;
            conn.send_event(&IpcEvent::new("Recovered", json!({"from_disk": true})));
        }
    }
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.iter().any(|a| a == "--thumb-one") {
        // T01 抓帧子进程模式：不初始化日志/看门狗/端口，独立退出
        std::process::exit(run_thumb_one_mode(&raw_args));
    }
    if raw_args.iter().any(|a| a == "--version") {
        println!(
            "{} {} (hc-core-svc)",
            hc_base::config::APP_NAME,
            hc_base::config::APP_VERSION
        );
        return;
    }
    hc_base::watch::spawn_guards_from_env();
    let token = arg_value("--token").unwrap_or_else(gen_token);
    let restarted = std::env::args().any(|a| a == "--restarted" || a == "--recovered");
    let root = arg_value("--root").map(PathBuf::from);
    let paths = match &root {
        Some(r) => Paths::load(r),
        None => Paths::discover(),
    }
    .unwrap_or_else(|e| {
        eprintln!("hc-core-svc: 路径初始化失败: {e}");
        std::process::exit(2);
    });
    let _ = hc_base::log::init("hc-core-svc", &paths.logs_dir, hc_base::log::Level::Info);
    let store = Store::open(paths).unwrap_or_else(|e| {
        eprintln!("hc-core-svc: Store::open 失败: {e}");
        std::process::exit(3);
    });
    let core = AppCore::new(store).unwrap_or_else(|e| {
        eprintln!("hc-core-svc: AppCore::new 失败: {e}");
        std::process::exit(4);
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| {
            eprintln!("hc-core-svc: tokio runtime: {e}");
            std::process::exit(5);
        });
    rt.block_on(async move {
        let server = Arc::new(IpcServer::bind(token).await.unwrap_or_else(|e| {
            eprintln!("hc-core-svc: IPC bind 失败: {e}");
            std::process::exit(6);
        }));
        // supervisor 等这一行：`READY <port>`
        println!("READY {}", server.local_addr().port());
        let core = Arc::new(Mutex::new(core));
        let mut tick = tokio::time::interval(Duration::from_millis(300));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            // B2：core 主循环打点；accept_tcp 是取消安全的（只 accept 不握手），select 定时醒来 beat，
            // 握手机制放到 spawn 任务里，不会因心跳 tick 取消握手中的客户端。
            hc_base::watch::beat();
            tokio::select! {
                r = server.accept_tcp() => match r {
                    Ok(stream) => {
                        let srv = server.clone();
                        let core = core.clone();
                        tokio::spawn(async move {
                            if let Ok(conn) = srv.handshake(stream).await {
                                serve_conn(srv.clone(), conn, core, restarted).await;
                            }
                        });
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                },
                _ = tick.tick() => {
                    // 时钟滴答：通知 30 秒到期由 Core::tick 清掉并广播 NoticeChanged(None)。
                    // 以前这里只 beat 不调 tick，过期通知永远留在 state.notice 里，控制台预览的
                    // `#noticePrev` 跑马灯一直挂着不消失（投影窗自己按 until_ms 判过期，不受影响）。
                    let now = hc_base::ids::now_ms();
                    let (evs, hint) = match core.lock() {
                        Ok(mut c) => {
                            let e = c.tick(now);
                            if !e.is_empty() {
                                let _ = c.write_prompter_state();
                                let _ = c.write_live_state();
                            }
                            let h = c.projection_activity_snapshot();
                            (e, Some(h))
                        }
                        Err(_) => (Vec::new(), None),
                    };
                    if let Some((active, sig)) = hint {
                        PROJ_VIDEO_ACTIVE.store(active, Ordering::Relaxed);
                        if let Ok(mut last_sig) = PROJ_SIG
                            .get_or_init(|| Mutex::new(String::new()))
                            .lock()
                        {
                            if *last_sig != sig {
                                *last_sig = sig;
                                PROJ_ACTIVITY_MS.store(t01_now_ms(), Ordering::Relaxed);
                            }
                        }
                    }
                    for e in evs {
                        server.broadcast(&event_to_ipc(&e));
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p2_transfer_progress_event_shape_and_clamp() {
        let ev = transfer_progress_event("export", 47, "正在打包素材 1/3");
        assert_eq!(ev.name, "TransferProgress");
        assert_eq!(ev.payload["dir"], "export");
        assert_eq!(ev.payload["pct"], 47);
        assert_eq!(ev.payload["msg"], "正在打包素材 1/3");
        let ev2 = transfer_progress_event("import", 250, "完成");
        assert_eq!(ev2.payload["pct"], 100);
    }

    #[test]
    fn legacy_api_names_are_exactly_83() {
        assert_eq!(LEGACY_API_NAMES.len(), 83);
        let mut uniq: Vec<&str> = LEGACY_API_NAMES.to_vec();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(uniq.len(), 83, "83 个旧函数名不能重名");
        for must in [
            "plan.list",
            "plan.addBible",
            "ui.show",
            "dom.probe",
            "notice.get",
        ] {
            assert!(LEGACY_API_NAMES.contains(&must), "缺 {must}");
        }
    }

    /// 旧数据夹具（tests/fixtures/old-data → 临时 data/）造一个真 AppCore。
    fn fixture_core(tag: &str) -> (PathBuf, Mutex<AppCore>) {
        let store_dir = std::env::temp_dir().join(format!("hc-core-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&store_dir);
        let data = store_dir.join("data");
        std::fs::create_dir_all(data.join("sessions")).unwrap();
        std::fs::write(store_dir.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
        let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
        for ent in std::fs::read_dir(&fx).unwrap().flatten() {
            let src = ent.path();
            let dst = data.join(ent.file_name());
            if src.is_dir() {
                std::fs::create_dir_all(&dst).unwrap();
                for sub in std::fs::read_dir(&src).unwrap().flatten() {
                    std::fs::copy(sub.path(), dst.join(sub.file_name())).unwrap();
                }
            } else {
                std::fs::copy(&src, &dst).unwrap();
            }
        }
        let paths = Paths::load(&store_dir).unwrap();
        let store = Store::open(paths).unwrap();
        (store_dir, Mutex::new(AppCore::new(store).unwrap()))
    }

    #[test]
    fn inbox_delete_and_clear_remove_received_files() {
        let (dir, core) = fixture_core("inbox-del-clear");
        let data = dir.join("data");
        let files = data.join("inbox").join("files");
        std::fs::create_dir_all(&files).unwrap();
        let f1 = files.join("a.mp3");
        let f2 = files.join("b.mp4");
        let keep_outside = dir.join("keep-outside.txt");
        std::fs::write(&f1, b"a").unwrap();
        std::fs::write(&f2, b"b").unwrap();
        std::fs::write(&keep_outside, b"keep").unwrap();
        inbox_write(
            &data,
            &json!({"version": 1, "items": [
                {"id": "ib-a", "kind": "file", "fileKind": "audio", "name": "a.mp3", "file": f1.to_string_lossy(), "status": "unread"},
                {"id": "ib-b", "kind": "file", "fileKind": "video", "name": "b.mp4", "file": f2.to_string_lossy(), "status": "unread"},
                {"id": "ib-out", "kind": "file", "fileKind": "other", "name": "outside.txt", "file": keep_outside.to_string_lossy(), "status": "unread"}
            ]}),
        )
        .unwrap();
        let h = |cmd: &str, args: Value| handle(&core, cmd, &args, false);
        // 单条删除：条目 + 对应电脑接收文件一起删；不越界删 data 之外的文件
        let del = h("inbox.delete", json!({"id": "ib-out"})).unwrap().0;
        assert_eq!(del["ok"], true);
        assert_eq!(del["deleted"].as_array().unwrap().len(), 0, "{del}");
        assert!(keep_outside.is_file(), "data 目录外的文件不能被收件箱删除");
        let del = h("inbox.delete", json!({"id": "ib-a"})).unwrap().0;
        assert_eq!(del["deleted"].as_array().unwrap().len(), 1, "{del}");
        assert!(!f1.exists(), "删除收件条目必须删掉电脑上接收的文件");
        assert!(f2.exists());
        // 清空：剩余条目的文件也一起删
        let clr = h("inbox.clear", json!({})).unwrap().0;
        assert_eq!(clr["ok"], true);
        assert_eq!(clr["removed"], 1);
        assert!(!f2.exists(), "清空收件箱必须删掉电脑上接收的文件");
        assert!(keep_outside.is_file());
        let list = h("inbox.list", json!({})).unwrap().0;
        assert_eq!(list["items"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn fav_folders_rename_move_copy_flow() {
        let (_dir, core) = fixture_core("fav-folders");
        let h = |cmd: &str, args: Value| handle(&core, cmd, &args, false);
        // 收藏三条（夹具第 0/1/2 项），新收藏依次插在最前：c,b,a
        let a = h("fav.save", json!({"kind":"item","item":0,"name":"甲收藏"}))
            .unwrap()
            .0;
        let b = h("fav.save", json!({"kind":"item","item":1,"name":"乙收藏"}))
            .unwrap()
            .0;
        let c = h("fav.save", json!({"kind":"item","item":2,"name":"丙收藏"}))
            .unwrap()
            .0;
        let id_a = a["favorite"]["id"].as_str().unwrap().to_string();
        let id_b = b["favorite"]["id"].as_str().unwrap().to_string();
        let id_c = c["favorite"]["id"].as_str().unwrap().to_string();
        // 新建文件夹 + 重名拒绝
        let f1 = h("fav.folder.create", json!({"name":"主日"})).unwrap().0;
        let fid1 = f1["folder"]["id"].as_str().unwrap().to_string();
        assert!(h("fav.folder.create", json!({"name":"主日"})).is_err());
        let f2 = h("fav.folder.create", json!({"name":"晚堂"})).unwrap().0;
        let fid2 = f2["folder"]["id"].as_str().unwrap().to_string();
        // 无效文件夹拒绝；移到文件夹
        assert!(h("fav.setFolder", json!({"id":id_a,"folderId":"nope"})).is_err());
        h("fav.setFolder", json!({"id":id_a,"folderId":fid1})).unwrap();
        h("fav.setFolder", json!({"id":id_c,"folderId":fid1})).unwrap();
        h("fav.setFolder", json!({"id":id_b,"folderId":fid2})).unwrap();
        // 主日组内顺序 c 在 a 前：a 上移 → a 排到 c 前
        let up_a = h("fav.move", json!({"id":id_a,"dir":"up"})).unwrap().0;
        assert_eq!(up_a["moved"], true);
        let list = h("fav.list", json!({})).unwrap().0;
        let ids: Vec<String> = list["favorites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap().to_string())
            .collect();
        let ia = ids.iter().position(|x| *x == id_a).unwrap();
        let ic = ids.iter().position(|x| *x == id_c).unwrap();
        assert!(ia < ic, "主日组内 a 应排到 c 前面: {ids:?}");
        assert_eq!(list["folders"].as_array().unwrap().len(), 2);
        // 组内首个再上移无效
        let up_again = h("fav.move", json!({"id":id_a,"dir":"up"})).unwrap().0;
        assert_eq!(up_again["moved"], false);
        // 改名 + 空名拒绝
        let rn = h("fav.rename", json!({"id":id_a,"name":"甲收藏改"}))
            .unwrap()
            .0;
        assert_eq!(rn["favorite"]["name"], "甲收藏改");
        assert!(h("fav.rename", json!({"id":id_a,"name":"  "})).is_err());
        // 复制：同文件夹、名字加副本、列表多一条
        let cp = h("fav.copy", json!({"id":id_a})).unwrap().0;
        assert_eq!(cp["favorite"]["name"], "甲收藏改 副本");
        assert_eq!(cp["favorite"]["folderId"], fid1);
        let list = h("fav.list", json!({})).unwrap().0;
        assert_eq!(list["favorites"].as_array().unwrap().len(), 4);
        // 文件夹改名 + 重名拒绝 + 上移
        let rn_f = h("fav.folder.rename", json!({"id":fid2,"name":"晚堂改"}))
            .unwrap()
            .0;
        assert_eq!(rn_f["folder"]["name"], "晚堂改");
        assert!(h("fav.folder.rename", json!({"id":fid2,"name":"主日"})).is_err());
        let fm = h("fav.folder.move", json!({"id":fid2,"dir":"up"}))
            .unwrap()
            .0;
        assert_eq!(fm["moved"], true);
        let list = h("fav.list", json!({})).unwrap().0;
        assert_eq!(list["folders"][0]["id"], fid2.as_str());
        // 删文件夹：里面 3 条收藏（a、c、副本）回到未分组
        let del_f = h("fav.folder.delete", json!({"id":fid1})).unwrap().0;
        assert_eq!(del_f["moved"], 3);
        let list = h("fav.list", json!({})).unwrap().0;
        assert_eq!(list["folders"].as_array().unwrap().len(), 1);
        for e in list["favorites"].as_array().unwrap() {
            assert_ne!(
                e["folderId"].as_str(),
                Some(fid1.as_str()),
                "文件夹删除后不应有收藏挂在已删文件夹"
            );
        }
        // 删收藏
        let del = h("fav.delete", json!({"id":id_b})).unwrap().0;
        assert_eq!(del["deleted"], true);
        let list = h("fav.list", json!({})).unwrap().0;
        assert_eq!(list["favorites"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn legacy_compat_debug_and_unmigrated_are_not_supported() {
        let (store_dir, core) = fixture_core("legacy-debug");
        for cmd in ["ui.show", "ui.probe", "dom.css", "dom.js", "dom.probe"] {
            let e = legacy_compat(&core, cmd, &json!({})).unwrap().unwrap_err();
            assert_eq!(e.code, codes::E_NOT_SUPPORTED, "{cmd}");
            assert!(e.message.contains("调试类函数不迁移"), "{}", e.message);
        }
        // P8-1 收尾：83 个旧名现在都有明确去处——home.show 已迁移（不再报未迁移），
        // 真正依赖外部旧数据的 importPC/importPect 明确指向 P9-4，未知命令还是 E_NOT_FOUND。
        let hs = handle(&core, "home.show", &json!({}), false).unwrap().0;
        assert_eq!(hs["home"], true);
        let e = handle(&core, "session.importPC", &json!({}), false).unwrap_err();
        assert_eq!(e.code, codes::E_INVALID);
        assert!(e.message.contains("path"), "{}", e.message);
        // 真正未知的命令还是 E_NOT_FOUND（交回 map_cmd）
        assert!(legacy_compat(&core, "nope.cmd", &json!({})).is_none());
        let e = handle(&core, "nope.cmd", &json!({}), false).unwrap_err();
        assert_eq!(e.code, codes::E_NOT_FOUND);
        // 已经在主流程实现的旧名不能被兼容层截胡（回归：bridge 测试曾因 tpl.list/notice.set 等被拦全红）
        for cmd in [
            "tpl.list",
            "notice.set",
            "display.close",
            "page.add",
            "plan.splice",
        ] {
            assert!(
                legacy_compat(&core, cmd, &json!({})).is_none(),
                "{cmd} 应交回主流程"
            );
        }
        let _ = std::fs::remove_dir_all(&store_dir);
    }

    #[test]
    fn legacy_compat_reads_and_write_aliases_on_old_fixture() {
        let (root, core) = fixture_core("legacy-read");
        let list = legacy_compat(&core, "plan.list", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        let arr = list.as_array().unwrap();
        assert_eq!(arr.len(), 19, "旧夹具 19 项");
        assert_eq!(arr[0]["i"], 0);
        assert!(arr[0]["name"].is_string() && arr[0]["type"].is_string());
        assert!(arr[0]["pages"].as_i64().unwrap() >= 1);
        let list2 = legacy_compat(&core, "plan.list", &json!({"withStyle": true}))
            .unwrap()
            .unwrap()
            .0;
        assert!(list2[0].get("body").is_some() && list2[0].get("title").is_some());
        let g = legacy_compat(&core, "plan.get", &json!({"i": 1}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(g["i"], 1);
        assert!(g["item"].is_object());
        let ge = legacy_compat(&core, "plan.get", &json!({"i": 99}))
            .unwrap()
            .unwrap_err();
        assert_eq!(ge.code, codes::E_NOT_FOUND);
        assert!(
            ge.message.contains("第 99 项不存在（共 19 项）"),
            "{}",
            ge.message
        );
        let rev = legacy_compat(&core, "plan.revision", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(rev["items"], 19);
        assert_eq!(rev["file"], "data/plan.json");
        let n = legacy_compat(&core, "notice.get", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(n["on"], false);
        assert_eq!(n["notice"], "");
        let st = legacy_compat(&core, "settings.get", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert!(st.is_object());
        // plan.addText 走 legacy_dispatch → 20 项；rename 改第 20 项名；del 删回 19
        let add = legacy_compat(
            &core,
            "plan.addText",
            &json!({"name": "旧接口文本", "lines": ["第一页", "第二页"]}),
        )
        .unwrap()
        .unwrap()
        .0;
        assert_eq!(add["ok"], true);
        assert_eq!(add["state"]["itemCount"], 20);
        let list3 = legacy_compat(&core, "plan.list", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(list3[19]["name"], "旧接口文本");
        assert_eq!(list3[19]["pages"], 2);
        legacy_compat(&core, "plan.rename", &json!({"i": 19, "name": "改过名"}))
            .unwrap()
            .unwrap();
        let list4 = legacy_compat(&core, "plan.list", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(list4[19]["name"], "改过名");
        let del = legacy_compat(&core, "plan.del", &json!({"i": 19}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(del["state"]["itemCount"], 19);
        // plan.addBible {ref:"约3:16"} → 按引用解析后加经文项
        let ab = legacy_compat(&core, "plan.addBible", &json!({"ref": "约3:16"}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(ab["ok"], true);
        assert_eq!(ab["state"]["itemCount"], 20);
        let list5 = legacy_compat(&core, "plan.list", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(list5[19]["type"], "bible");
        assert_eq!(list5[19]["name"], "约3:16");
        assert!(list5[19]["verses"].as_i64().unwrap() >= 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_compat_reads_batch2_on_old_fixture() {
        let (root, core) = fixture_core("legacy-read2");
        let tags = legacy_compat(&core, "tags.list", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert!(
            tags.is_object() || tags.is_array() || tags.is_null(),
            "tags.list 应返回对象: {tags}"
        );
        let tree = legacy_compat(&core, "songs.tree", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert!(tree["builtin"].as_i64().unwrap() >= 1, "songs.tree: {tree}");
        assert!(tree["tree"].is_array());
        let ps = legacy_compat(&core, "page.state", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(ps["i"], 0);
        assert_eq!(ps["page"], 0);
        assert!(ps["type"].is_string() && !ps["type"].as_str().unwrap().is_empty());
        assert!(ps["pages"].as_i64().unwrap() >= 1);
        let pl = legacy_compat(&core, "page.list", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(
            pl.as_array().unwrap().len(),
            ps["pages"].as_u64().unwrap() as usize
        );
        assert!(pl[0]["id"].is_string() && pl[0]["role"].is_string());
        let sc = legacy_compat(&core, "session.current", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert!(sc.get("on").is_some() && sc.get("id").is_some());
        // 只读名字不能被 legacy_compat 截胡（songs.search 等在主流程）
        for cmd in [
            "songs.search",
            "bible.books",
            "session.open",
            "display.open",
            "tags.list",
        ] {
            let claimed = legacy_compat(&core, cmd, &json!({})).is_some();
            assert_eq!(claimed, cmd == "tags.list", "{cmd}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_compat_writes_batch2_on_old_fixture() {
        let (root, core) = fixture_core("legacy-write2");
        // settings.set {patch:{}} → 原样重设（触发 SettingsChanged）
        let ss = legacy_compat(&core, "settings.set", &json!({"patch": {}}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(ss["ok"], true);
        assert!(ss["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e == "SettingsChanged"));
        // page.bg / item.free / item.freeOff
        let pb = legacy_compat(&core, "page.bg", &json!({"page": 0, "path": "bg-test.jpg"}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(pb["ok"], true);
        let fr = legacy_compat(
            &core,
            "item.free",
            &json!({"page": 0, "blocks": [{"type": "text", "text": "自由块", "x": 10, "y": 20, "w": 60, "fs": 4}]}),
        )
        .unwrap()
        .unwrap()
        .0;
        assert_eq!(fr["ok"], true);
        let off = legacy_compat(&core, "item.freeOff", &json!({"page": 0}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(off["ok"], true);
        // tags.add / rename / del
        legacy_compat(&core, "tags.add", &json!({"name": "测试用途"}))
            .unwrap()
            .unwrap();
        legacy_compat(
            &core,
            "tags.rename",
            &json!({"from": "测试用途", "to": "测试用途2"}),
        )
        .unwrap()
        .unwrap();
        legacy_compat(&core, "tags.del", &json!({"name": "测试用途2"}))
            .unwrap()
            .unwrap();
        // songs.lib.create / delete、mylib.reload
        let lc = legacy_compat(&core, "songs.lib.create", &json!({"name": "测试歌本"}))
            .unwrap()
            .unwrap()
            .0;
        assert!(
            lc["libs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x == "测试歌本"),
            "{lc}"
        );
        let ld = legacy_compat(&core, "songs.lib.delete", &json!({"name": "测试歌本"}))
            .unwrap()
            .unwrap()
            .0;
        assert!(
            !ld["libs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x == "测试歌本"),
            "{ld}"
        );
        let mr = legacy_compat(&core, "mylib.reload", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(mr["ok"], true);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_compat_remaining_fourteen_old_shapes_on_old_fixture() {
        let (root, core) = fixture_core("legacy-remaining14");
        let call = |cmd: &str, args: Value| -> Value {
            legacy_compat(&core, cmd, &args)
                .unwrap_or_else(|| panic!("{cmd} 应被 legacy_compat 认领"))
                .unwrap_or_else(|e| panic!("{cmd} 失败: {}", e.message))
                .0
        };
        // plan.setText：text 改行 / poem 改 sections / bible 拒绝（夹具没经文项，先加一项约3:16）
        let _ = call("plan.addBible", json!({"ref": "约3:16"}));
        let list = call("plan.list", json!({}));
        let arr = list.as_array().unwrap();
        let text_i = arr.iter().find(|x| x["type"] == "text").unwrap()["i"].clone();
        let poem_i = arr.iter().find(|x| x["type"] == "poem").unwrap()["i"].clone();
        let bible_i = arr.iter().find(|x| x["type"] == "bible").unwrap()["i"].clone();
        let pt = call(
            "plan.setText",
            json!({"i": text_i, "lines": ["第一行", "第二行"]}),
        );
        assert!(pt["pages"].as_u64().unwrap() >= 2, "{pt}");
        let pp = call(
            "plan.setText",
            json!({"i": poem_i, "sections": [{"label": "主歌", "lines": ["词一", "词二"]}]}),
        );
        assert!(pp["pages"].as_u64().unwrap() >= 2, "{pp}");
        let pe = legacy_compat(
            &core,
            "plan.setText",
            &json!({"i": bible_i, "lines": ["不能改"]}),
        )
        .unwrap()
        .unwrap_err();
        assert_eq!(pe.code, codes::E_INVALID);
        assert!(pe.message.contains("经文正文来自经文库"), "{}", pe.message);

        // item.use / plan.useFilter / tags.list counts
        let iu = call("item.use", json!({"i": text_i, "use": "测试用途A"}));
        assert_eq!(iu["use"], "测试用途A");
        let tl = call("tags.list", json!({}));
        assert_eq!(tl["counts"]["测试用途A"], 1, "{tl}");
        let pf = call("plan.useFilter", json!({"use": "测试用途A"}));
        assert_eq!(pf["filter"], "测试用途A");
        assert_eq!(pf["showing"], 1);
        assert_eq!(pf["total"], arr.len());
        let off = call("item.use", json!({"i": text_i, "use": ""}));
        assert_eq!(off["use"], "");

        // tpl.use：按名字挂/摘用途
        let tpls = handle(&core, "tpl.list", &json!({}), false).unwrap().0;
        let tname = tpls[0]["name"].as_str().unwrap().to_string();
        let tu = call("tpl.use", json!({"name": tname, "use": "测试模板用途"}));
        assert_eq!(tu["use"], "测试模板用途");
        assert!(tu["uses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "测试模板用途"));
        let tu2 = call("tpl.use", json!({"name": tname, "use": ""}));
        assert_eq!(tu2["use"], "");

        // item.freeEdit 开关
        let fe = call("item.freeEdit", json!({"on": true}));
        assert_eq!(fe["edit"], true);
        let fe2 = call("item.freeEdit", json!({"on": false}));
        assert_eq!(fe2["edit"], false);

        // lib.items / lib.apply
        let li = call("lib.items", json!({"limit": 5}));
        assert!(li["total"].as_u64().unwrap() >= 1, "{li}");
        assert!(li["items"].as_array().unwrap().len() <= 5);
        let file = li["items"][0]["file"].as_str().unwrap().to_string();
        let la = call("lib.apply", json!({"file": file}));
        assert_eq!(la["bg"], file);
        let lbad = legacy_compat(&core, "lib.apply", &json!({"file": "不存在素材.xyz"}))
            .unwrap()
            .unwrap_err();
        assert_eq!(lbad.code, codes::E_NOT_FOUND);

        // bible.versions / bible.version（fixture 无 content/library → 只有当前一卷，切版本报 NotFound）
        let bv = call("bible.versions", json!({}));
        assert_eq!(bv["current"], "CUVS");
        assert!(!bv["list"].as_array().unwrap().is_empty());
        let bve = legacy_compat(&core, "bible.version", &json!({"key": "NOPE"}))
            .unwrap()
            .unwrap_err();
        assert_eq!(bve.code, codes::E_NOT_FOUND);

        // home.show / hide / manage
        assert_eq!(call("home.show", json!({}))["home"], true);
        assert_eq!(call("home.hide", json!({}))["home"], false);
        let hms = call("home.manage", json!({"on": true, "pick": ["s1"]}));
        assert_eq!(hms["manage"], true);
        assert_eq!(hms["picked"], json!(["s1"]));

        // songs.add 旧响应形状 + 我的歌库可查/可改词
        let sa = call(
            "songs.add",
            json!({"name": "旧名测试新歌专用", "sections": [{"label": "", "lines": ["阿们"]}]}),
        );
        assert_eq!(sa["name"], "旧名测试新歌专用");
        assert_eq!(sa["lib"], "默认歌库");
        assert_eq!(sa["sections"], 1);
        let sg = call("songs.get", json!({"name": "旧名测试新歌专用"}));
        assert_eq!(sg["name"], "旧名测试新歌专用");
        let sl = call(
            "songs.setLyrics",
            json!({"id": sa["id"], "sections": [{"label": "", "lines": ["改过"]}]}),
        );
        assert_eq!(sl["name"], "旧名测试新歌专用");
        assert_eq!(sl["sections"], 1);
        let sdup = legacy_compat(&core, "songs.add", &json!({"name": "旧名测试新歌专用"}))
            .unwrap()
            .unwrap_err();
        assert_eq!(sdup.code, codes::E_INVALID);
        // importPC/importPect 明确指向 P9-4
        for cmd in ["session.importPC", "session.importPect"] {
            let e = legacy_compat(&core, cmd, &json!({})).unwrap().unwrap_err();
            assert_eq!(e.code, codes::E_INVALID, "{cmd}");
            assert!(e.message.contains("path"), "{}", e.message);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn golden_api_samples_shape_stable() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/api");
        for f in [
            "help.json",
            "ping.json",
            "call_plan_list.json",
            "call_plan_get.json",
            "call_notice_get.json",
            "call_settings_get.json",
            "call_tags_list.json",
            "call_page_state.json",
            "call_songs_tree.json",
        ] {
            let raw = std::fs::read_to_string(dir.join(f))
                .unwrap_or_else(|e| panic!("缺金样本 {f}: {e}"));
            assert!(
                serde_json::from_str::<Value>(&raw).is_ok(),
                "{f} 不是合法 JSON"
            );
        }
        let load = |f: &str| -> Value {
            serde_json::from_str(&std::fs::read_to_string(dir.join(f)).unwrap()).unwrap()
        };
        // 金样本关键字段存在
        let gl = load("call_plan_list.json");
        for k in ["i", "type", "name", "pages"] {
            assert!(gl["data"][0].get(k).is_some(), "金样本 plan.list 缺 {k}");
        }
        assert!(load("call_notice_get.json")["data"].get("on").is_some());
        assert!(load("call_settings_get.json")["data"]
            .get("scale")
            .is_some());
        assert!(load("call_page_state.json")["data"].get("pages").is_some());
        // 当前实现与金样本同口径
        let (root, core) = fixture_core("golden-api");
        let pl = legacy_compat(&core, "plan.list", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        for k in ["i", "type", "name", "pages"] {
            assert!(pl[0].get(k).is_some(), "当前 plan.list 缺 {k}: {}", pl[0]);
        }
        let ng = legacy_compat(&core, "notice.get", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert!(ng.get("notice").is_some() && ng.get("on").is_some(), "{ng}");
        let sg = legacy_compat(&core, "settings.get", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert!(sg.get("scale").is_some(), "{sg}");
        let pg = legacy_compat(&core, "page.state", &json!({}))
            .unwrap()
            .unwrap()
            .0;
        assert!(pg.get("pages").is_some(), "{pg}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn map_cmd_plan_paste_and_set_name_2026_12_27() {
        // 2026-12-27 P0-3：整份节目单粘贴 / 节目单改名（不能落到 legacy plan.rename 上）
        let items = vec![json!({"type": "text", "name": "新文本", "lines": ["a"]})];
        assert_eq!(
            map_cmd("plan.pasteItems", &json!({"items": items})).unwrap(),
            Cmd::PlanPasteItems {
                items: items.clone()
            }
        );
        assert_eq!(
            map_cmd("plan.pasteItems", &json!({})).unwrap_err().code,
            codes::E_INVALID
        );
        assert_eq!(
            map_cmd("plan.setName", &json!({"name": "新名字"})).unwrap(),
            Cmd::PlanSetName {
                name: "新名字".into()
            }
        );
        assert_eq!(
            map_cmd("plan.setName", &json!({})).unwrap_err().code,
            codes::E_INVALID
        );
        // 不能被 legacy 兼容层截胡（old plan.rename 语义是改项名，别撞上）
        let (store_dir, core) = fixture_core("plan-paste-setname-legacy");
        for cmd in ["plan.pasteItems", "plan.setName"] {
            assert!(legacy_compat(&core, cmd, &json!({})).is_none(), "{cmd}");
        }
        let _ = std::fs::remove_dir_all(&store_dir);
    }

    #[test]
    fn map_cmd_covers_navigation_and_rejects_unknown() {
        assert_eq!(
            map_cmd("nav.itemNext", &json!({})).unwrap(),
            Cmd::NavItemNext
        );
        assert_eq!(
            map_cmd("nav.goto", &json!({"item": 3, "page": 2})).unwrap(),
            Cmd::NavGoto {
                item: Some(3),
                page: Some(2)
            }
        );
        assert_eq!(
            map_cmd("nav.gotoNo", &json!({"no": 5})).unwrap(),
            Cmd::NavGotoNo(5)
        );
        assert_eq!(map_cmd("undo", &json!({})).unwrap(), Cmd::Undo);
        let add = map_cmd(
            "item.addText",
            &json!({"name": "欢迎", "lines": ["a", "b"]}),
        )
        .unwrap();
        assert_eq!(
            add,
            Cmd::ItemAddText {
                name: "欢迎".into(),
                lines: vec!["a".into(), "b".into()]
            }
        );
        assert_eq!(
            map_cmd("nope.cmd", &json!({})).unwrap_err().code,
            codes::E_NOT_FOUND
        );
        assert_eq!(
            map_cmd("item.del", &json!({})).unwrap_err().code,
            codes::E_INVALID
        );
        // P6-4：媒体命令与状态上报
        assert_eq!(
            map_cmd(
                "media.cmd",
                &json!({"target": "bgm", "action": "play", "args": {"path": "a.mp3"}})
            )
            .unwrap(),
            Cmd::Media {
                action: "play".into(),
                target: "bgm".into(),
                args: json!({"path": "a.mp3"}),
            }
        );
        assert_eq!(
            map_cmd("media.cmd", &json!({"action": "pause"}))
                .unwrap_err()
                .code,
            codes::E_INVALID
        );
        assert_eq!(
            map_cmd("media.stateSet", &json!({"state": {"target": "bgm"}})).unwrap(),
            Cmd::MediaStateSet {
                state: json!({"target": "bgm"})
            }
        );
        // P7-3：场次命令
        assert_eq!(
            map_cmd("session.new", &json!({"name": "周日晚堂"})).unwrap(),
            Cmd::SessionNew {
                name: "周日晚堂".into()
            }
        );
        assert_eq!(
            map_cmd("session.open", &json!({"id": "s1"})).unwrap(),
            Cmd::SessionOpen { id: "s1".into() }
        );
        assert_eq!(
            map_cmd("session.rename", &json!({"id": "s1", "name": "改名"})).unwrap(),
            Cmd::SessionRename {
                id: "s1".into(),
                name: "改名".into()
            }
        );
        assert_eq!(
            map_cmd("session.save", &json!({})).unwrap(),
            Cmd::SessionSave
        );
        assert_eq!(
            map_cmd("session.del", &json!({"ids": ["a", "b"]})).unwrap(),
            Cmd::SessionDel {
                ids: vec!["a".into(), "b".into()]
            }
        );
        // 单 id 写法 / 空数组报错
        assert_eq!(
            map_cmd("session.del", &json!({"id": "a"})).unwrap(),
            Cmd::SessionDel {
                ids: vec!["a".into()]
            }
        );
        assert_eq!(
            map_cmd("session.del", &json!({"ids": []}))
                .unwrap_err()
                .code,
            codes::E_INVALID
        );
        assert_eq!(
            map_cmd("session.del", &json!({})).unwrap_err().code,
            codes::E_INVALID
        );
        // P7-6：投屏命令
        assert_eq!(
            map_cmd("display.cmd", &json!({"action": "fullscreen"})).unwrap(),
            Cmd::Display {
                action: "fullscreen".into(),
                monitor: None
            }
        );
        assert_eq!(
            map_cmd(
                "display.cmd",
                &json!({"action": "fullscreen", "monitor": 2})
            )
            .unwrap(),
            Cmd::Display {
                action: "fullscreen".into(),
                monitor: Some(2)
            }
        );
        assert_eq!(
            map_cmd("display.open", &json!({})).unwrap(),
            Cmd::Display {
                action: "fullscreen".into(),
                monitor: None
            }
        );
        assert_eq!(
            map_cmd("display.close", &json!({})).unwrap(),
            Cmd::Display {
                action: "hide".into(),
                monitor: None
            }
        );
        // 2026-12-29：PPT 放映时投影窗让位/恢复（只发显示指令，不改投影 open 状态）
        assert_eq!(
            map_cmd("display.cmd", &json!({"action": "ppt-hold"})).unwrap(),
            Cmd::Display {
                action: "ppt-hold".into(),
                monitor: None
            }
        );
        assert_eq!(
            map_cmd("display.cmd", &json!({"action": "ppt-resume"})).unwrap(),
            Cmd::Display {
                action: "ppt-resume".into(),
                monitor: None
            }
        );
        assert_eq!(
            map_cmd("display.cmd", &json!({})).unwrap_err().code,
            codes::E_INVALID
        );
        // P7-5：按页纯色底衬
        assert_eq!(
            map_cmd(
                "page.bgColorSet",
                &json!({"item": 1, "page": 2, "color": "#112233"})
            )
            .unwrap(),
            Cmd::PageBgColorSet {
                item: 1,
                page: 2,
                color: "#112233".into()
            }
        );
        // 痛点专项：段落/模板/组合命令映射
        assert_eq!(
            map_cmd("sec.move", &json!({"item": 2, "from": 0, "to": 1})).unwrap(),
            Cmd::SecMove {
                item: 2,
                from: 0,
                to: 1
            }
        );
        assert_eq!(
            map_cmd("tpl.applyAll", &json!({"kind": "bible"})).unwrap(),
            Cmd::TplApplyAll {
                kind: "bible".into()
            }
        );
        assert_eq!(
            map_cmd("tpl.applyAll", &json!({})).unwrap(),
            Cmd::TplApplyAll {
                kind: "song".into()
            }
        );
        assert_eq!(
            map_cmd("tpl.default", &json!({"name": "999"})).unwrap(),
            Cmd::TplDefault {
                kind: String::new(),
                name: "999".into()
            }
        );
        assert_eq!(
            map_cmd("tpl.default", &json!({"name": "999", "kind": "bible"})).unwrap(),
            Cmd::TplDefault {
                kind: "bible".into(),
                name: "999".into()
            }
        );
        assert_eq!(
            map_cmd("tpl.delete", &json!({"name": "x"})).unwrap(),
            Cmd::TplDelete { name: "x".into() }
        );
        assert_eq!(
            map_cmd("tpl.rename", &json!({"from": "a", "to": "b"})).unwrap(),
            Cmd::TplRename {
                from: "a".into(),
                to: "b".into()
            }
        );
        assert_eq!(
            map_cmd("tpl.copy", &json!({"from": "a", "to": "b"})).unwrap(),
            Cmd::TplCopy {
                from: "a".into(),
                to: "b".into()
            }
        );
        assert_eq!(
            map_cmd("combo.save", &json!({"name": "副歌", "item": 3})).unwrap(),
            Cmd::ComboSave {
                name: "副歌".into(),
                item: 3
            }
        );
        assert_eq!(
            map_cmd("combo.del", &json!({"name": "副歌"})).unwrap(),
            Cmd::ComboDel {
                name: "副歌".into()
            }
        );
        assert_eq!(
            map_cmd(
                "tpl.save",
                &json!({"template": {"name": "新模板", "kind": "song"}})
            )
            .unwrap(),
            Cmd::TplSave {
                template: Template {
                    name: "新模板".into(),
                    kind: "song".into(),
                    ..Default::default()
                }
            }
        );
        assert_eq!(
            map_cmd("tpl.save", &json!({})).unwrap_err().code,
            codes::E_INVALID
        );
        // style target 解析
        assert_eq!(
            style_target_arg(&json!({})).unwrap(),
            hc_core::StyleTarget::Body
        );
        assert_eq!(
            style_target_arg(&json!({"target": "title"})).unwrap(),
            hc_core::StyleTarget::Title
        );
        assert_eq!(
            style_target_arg(&json!({"target": "nope"}))
                .unwrap_err()
                .code,
            codes::E_INVALID
        );
    }

    #[test]
    fn event_to_ipc_names_and_payloads() {
        let e = event_to_ipc(&Event::PlanChanged {
            revision: 7,
            dirty: true,
            item_count: 19,
        });
        assert_eq!(e.name, "PlanChanged");
        assert_eq!(e.payload["revision"], 7);
        assert_eq!(e.payload["itemCount"], 19);
        let e = event_to_ipc(&Event::StageDoc {
            doc: json!({"page": 1}),
            seq: 9,
        });
        assert_eq!(e.name, "StageDoc");
        assert_eq!(e.payload["seq"], 9);
        let e = event_to_ipc(&Event::NoticeChanged(None));
        assert_eq!(e.name, "NoticeChanged");
        assert!(e.payload.is_null());
        let e = event_to_ipc(&Event::Recovered { from_disk: true });
        assert_eq!(e.payload["from_disk"], true);
        let e = event_to_ipc(&Event::MediaCmd {
            action: "play".into(),
            target: "audio".into(),
            args: json!({}),
        });
        assert_eq!(e.name, "MediaCmd");
    }
    // ===== 2026-12-28 P0 新命令/新行为单测 =====
    #[test]
    fn map_cmd_p0_sec_copy_cover_commands() {
        assert_eq!(
            map_cmd(
                "item.secOp",
                &json!({"index": 2, "page": 1, "op": "split", "text": "a", "after": "b"})
            )
            .unwrap(),
            Cmd::ItemSecOp {
                index: 2,
                page: 1,
                op: "split".into(),
                text: Some("a".into()),
                after: Some("b".into())
            }
        );
        assert_eq!(
            map_cmd("session.copy", &json!({"id": "s1"})).unwrap(),
            Cmd::SessionCopy {
                id: "s1".into(),
                name: None
            }
        );
        assert_eq!(
            map_cmd("session.copy", &json!({"id": "s1", "name": "副本名"})).unwrap(),
            Cmd::SessionCopy {
                id: "s1".into(),
                name: Some("副本名".into())
            }
        );
        // 新命令不被 legacy_compat 截胡，能直接走到 handle
        let (dir, core) = fixture_core("p0-map-cmd");
        for cmd in ["session.setCover", "session.clearCover"] {
            assert!(legacy_compat(&core, cmd, &json!({})).is_none(), "{cmd}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cover_jpeg_center_crops_to_800x450() {
        let dir = std::env::temp_dir().join(format!("hc-cover-test-{}", hc_base::ids::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.png");
        // 400x200 图：中间放绿块，验证裁成 16:9 后输出 800x450、JPEG 能解码
        let mut img = image::RgbImage::from_pixel(400, 200, image::Rgb([200, 30, 30]));
        for y in 50..150 {
            for x in 150..250 {
                img.put_pixel(x, y, image::Rgb([20, 200, 40]));
            }
        }
        img.save(&src).unwrap();
        let jpg = cover_jpeg_from_path(&src).unwrap();
        let out = image::load_from_memory(&jpg).unwrap();
        assert_eq!((out.width(), out.height()), (800, 450));
        assert!(jpg.len() > 1000);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn p0_3_mylib_search_and_middle_column_lyric_writeback() {
        let (dir, core) = fixture_core("p0-3-mylib");
        let (r, _) = handle(
            &core,
            "songs.add",
            &json!({"name": "恩典测试歌", "lib": "恩典小组", "sections": [
                {"label": "1", "lines": ["旧的第一句", "旧的第二句"]},
                {"label": "2", "lines": ["旧副歌"]}
            ]}),
            false,
        )
        .unwrap();
        let song_id = r
            .get("id")
            .and_then(Value::as_i64)
            .expect("songs.add 返回 id");
        // 搜索能搜到我的歌库（带 lib + my 标志，供诗歌本歌库树筛选）
        let (list, _) = handle(&core, "songs.search", &json!({"q": "恩典测试歌"}), false).unwrap();
        assert!(list
            .as_array()
            .unwrap()
            .iter()
            .any(
                |s| s.get("name").and_then(Value::as_str) == Some("恩典测试歌")
                    && s.get("lib").and_then(Value::as_str) == Some("恩典小组")
                    && s.get("my") == Some(&json!(true))
            ));
        // item.addSong 带我的歌库名 → 绑定 songId/songLib；中栏 item.setText 改词 → 回写我的歌库
        handle(&core, "session.new", &json!({"name": "P0-3 测试场"}), false).unwrap();
        handle(
            &core,
            "item.addSong",
            &json!({"name": "恩典测试歌", "lib": "恩典小组", "sections": [
                {"label": "1", "lines": ["旧的第一句", "旧的第二句"]},
                {"label": "2", "lines": ["旧副歌"]}
            ]}),
            false,
        )
        .unwrap();
        let item_idx = {
            let c = core.lock().unwrap();
            c.plan()
                .items
                .iter()
                .position(|it| it.get("songId") == Some(&json!(song_id)))
                .expect("songId 已绑定")
        };
        handle(
            &core,
            "item.setText",
            &json!({"index": item_idx, "page": 1, "text": "改后的第一句\n改后的第二句"}),
            false,
        )
        .unwrap();
        let my = core.lock().unwrap().mylib().unwrap();
        let s = my
            .get("songs")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .find(|s| s.get("id").and_then(Value::as_i64) == Some(song_id))
            .unwrap();
        let lines = s.get("sections").and_then(Value::as_array).unwrap()[0]
            .get("lines")
            .and_then(Value::as_array)
            .unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["改后的第一句", "改后的第二句"]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn p0_4_bible_resolve_multi_chapter_and_fullwidth() {
        let (dir, core) = fixture_core("p0-4-bible");
        let (r, _) = handle(&core, "bible.resolve", &json!({"ref": "创１－３"}), false).unwrap();
        assert_eq!(r.get("book").and_then(Value::as_str), Some("创世记"));
        assert_eq!(r.get("ch1").and_then(Value::as_u64), Some(1));
        assert_eq!(r.get("ch2").and_then(Value::as_u64), Some(3));
        let entries = r.get("entries").and_then(Value::as_array).unwrap();
        assert!(
            entries.len() > 50,
            "创1-3 应返回三章全部经节，实际 {}",
            entries.len()
        );
        let chapters: std::collections::HashSet<u64> = entries
            .iter()
            .filter_map(|e| e.get("ch").and_then(Value::as_u64))
            .collect();
        assert_eq!(chapters.len(), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lan_info_phone_entries_and_notify() {
        let (dir, core) = fixture_core("lan-info");
        let data = dir.join("data");
        std::fs::write(
            data.join("lan.json"),
            json!({"host": "192.168.1.8", "port": 9380}).to_string(),
        )
        .unwrap();
        let (v, _) = handle(&core, "lan.info", &json!({}), false).unwrap();
        assert_eq!(v["ok"], true);
        let links = v["links"].as_array().unwrap();
        let keys: Vec<&str> = links.iter().map(|x| x["key"].as_str().unwrap()).collect();
        assert_eq!(
            keys,
            vec!["full", "pptInbox", "pptPlay", "upload", "page", "program"]
        );
        let labels: Vec<&str> = links.iter().map(|x| x["label"].as_str().unwrap()).collect();
        assert_eq!(
            labels,
            vec![
                "全部功能",
                "PPT到收件箱",
                "PPT不到收件箱",
                "上传",
                "只翻页",
                "节目单"
            ]
        );
        assert_eq!(links[5]["path"], "/ml");
        assert_eq!(links[5]["url"], "http://192.168.1.8:9380/ml");
        assert_eq!(links[1]["url"], "http://192.168.1.8:9380/mi");
        assert_eq!(links[2]["url"], "http://192.168.1.8:9380/mr");

        let (r, _) = handle(
            &core,
            "lan.notify",
            &json!({"text": "请下一节负责人上台"}),
            false,
        )
        .unwrap();
        assert_eq!(r["ok"], true);
        let saved: Value =
            serde_json::from_slice(&std::fs::read(data.join("phone-notice.json")).unwrap())
                .unwrap();
        assert_eq!(saved["text"], "请下一节负责人上台");
        assert!(saved["id"].as_str().unwrap().starts_with("pn-"));
        let (chat, _) = handle(&core, "lan.chat", &json!({}), false).unwrap();
        assert_eq!(chat["ok"], true);
        assert_eq!(chat["messages"].as_array().unwrap().len(), 1);
        assert_eq!(chat["messages"][0]["from"], "pc");
        assert_eq!(chat["messages"][0]["text"], "请下一节负责人上台");
        // 手机端回复写入同一聊天文件后，电脑端 lan.chat 能读回来
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(data.join("phone-chat.jsonl"))
                .unwrap();
            writeln!(f, "{}", json!({"id": "pm-test-1", "from": "phone", "text": "收到，马上上台", "ts": 1234567891u64})).unwrap();
        }
        let (chat2, _) = handle(&core, "lan.chat", &json!({}), false).unwrap();
        assert_eq!(chat2["messages"].as_array().unwrap().len(), 2);
        assert_eq!(chat2["messages"][1]["from"], "phone");
        assert_eq!(chat2["messages"][1]["text"], "收到，马上上台");
        assert!(handle(&core, "lan.notify", &json!({"text": "   "}), false).is_err());
        assert!(handle(
            &core,
            "lan.notify",
            &json!({"text": "字".repeat(201)}),
            false
        )
        .is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn program_bg_get_set_and_clamp() {
        let (dir, core) = fixture_core("program-bg");
        let (d, _) = handle(&core, "programBg.get", &json!({}), false).unwrap();
        assert_eq!(d["config"]["mode"], "follow");
        assert_eq!(d["config"]["dim"], 0.42);
        assert_eq!(d["config"]["bgColor"], "#0b1220");

        let (s, _) = handle(
            &core,
            "programBg.set",
            &json!({"config": {
                "mode": "custom", "path": "D:/bg/cover.png", "dim": 5, "blur": -2, "bgColor": "bad"
            }}),
            false,
        )
        .unwrap();
        assert_eq!(s["config"]["mode"], "custom");
        assert_eq!(s["config"]["dim"], 0.92);
        assert_eq!(s["config"]["blur"], 0.0);
        assert_eq!(s["config"]["bgColor"], "#0b1220");
        assert_eq!(s["config"]["path"], "D:/bg/cover.png");
        let saved: Value = serde_json::from_slice(
            &std::fs::read(dir.join("data").join("program-bg.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["mode"], "custom");
        assert!(saved["version"].as_i64().unwrap() > 0);

        // 再次读取：持久化的 custom 生效
        let (g, _) = handle(&core, "programBg.get", &json!({}), false).unwrap();
        assert_eq!(g["config"]["mode"], "custom");
        assert_eq!(g["config"]["path"], "D:/bg/cover.png");
        // 非法 mode 回落 follow，合法 #rrggbb 保留
        let (s2, _) = handle(
            &core,
            "programBg.set",
            &json!({"config": {
                "mode": "weird", "dim": -1, "blur": 30, "bgColor": "#FFE6B7"
            }}),
            false,
        )
        .unwrap();
        assert_eq!(s2["config"]["mode"], "follow");
        assert_eq!(s2["config"]["dim"], 0.0);
        assert_eq!(s2["config"]["blur"], 20.0);
        assert_eq!(s2["config"]["bgColor"], "#FFE6B7");
        let _ = std::fs::remove_dir_all(dir);
    }
}
