//! 预览/图像服务（v1.1 W3，施工图 §6.2）：`hcimg` 自定义协议出图。
//!
//! - 独立渲染线程持有 `hc_stage::StageRenderer`（Direct2D/DirectWrite 对象非 Send、WIC/D2D 离屏目标按线程复用），
//!   协议线程/命令通过通道把请求丢进渲染线程串行处理；2026-12-28 起 `/thumb` 轮流分给 N 条独立 `hc-ui-thumb-*`
//!   worker（各自一份 Inner/LRU），Preview/Overlay/Bg/Meta 仍走主线 `hc-ui-preview`，页面墙首屏不再排长队；
//! - `/thumb/<item>/<page>`：320×180 静态海报（**不注入视频帧**，视频背景画该页海报）；
//!   `/preview/<item>/<page>`：960×540 整页；`/overlay/<item>/<page>`：960×540 透明叠加层（视频页用，α=0 底）；
//! - 视频页本身由前端 `<video>` 播（方案 B，硬件解码，Rust 不逐帧解码）；[`PreviewService::meta`] 告诉前端
//!   这一页是图还是视频、视频绝对路径、doc 指纹；
//! - 缓存 key=(item,page,doc_hash)，LRU：thumbs 64 / previews 8 / overlays 8；doc 的 `now_ms` 取秒级（`now_ms_sec`）。

use hc_model::Plan;
use hc_stage::{BgraBitmap, StageRenderer, VideoSlot};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

/// 内存里留 72 张缩略图（PNG 字节，约 4~6MB）：67 页的节目一次看完也不把前面的挤掉。
/// 2026-12-29 优化：128→72（仍 ≥67），且缩略图落盘缓存命中后本来就不用重渲，省下多 worker 重复常驻的 PNG 堆。
const THUMB_CAP: usize = 72;
// 老数据里的「祷告」有 67 页：内存 LRU 至少要装得下整墙
const _: () = assert!(THUMB_CAP >= 67);
const PREVIEW_CAP: usize = 8;
const OVERLAY_CAP: usize = 8;
/// W6a 编辑画布底图（只背景，不带字/块/图/通知）：4 张够切页用。
const BG_CAP: usize = 4;
/// 页面墙缩略图（静态海报）磁盘缓存：重启 / 内存 LRU 淘汰 / WebView 缓存过期后直接读盘，不再重渲。
/// 目录在 dataRoot 下的 `thumbs-poster/`；文件按 (缓存格式版本, item, page, doc_hash) 命名，
/// 内容变 → doc_hash 变 → 自然换文件；渲染器改版时把 `THUMB_DISK_VER` 加 1 即可整体失效（旧文件由修剪清掉）。
const THUMB_DISK_DIR: &str = "thumbs-poster";
const THUMB_DISK_VER: &str = "v1";
/// 磁盘上最多留多少张海报 PNG（约 ×30KB ≈ 24MB）；超过就按最旧修改时间删回这么多。
const THUMB_DISK_MAX: usize = 800;
/// 每写这么多次才扫一次目录做修剪，避免每次出图都 read_dir。
const THUMB_DISK_PRUNE_EVERY: usize = 128;
static THUMB_DISK_PUTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// 写盘临时文件名序号（多条 thumb worker 并发写同一张图时各用各的 .tmp，不互抢）。
static THUMB_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 出图类型（对应 `hcimg` 路由首段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImgKind {
    Thumb,
    Preview,
    Overlay,
    /// W6a：`/bg/<item>/<page>` 只要背景（清掉标题/行/块/叠加图/倒计时/通知）——逐字编辑工作台的画布底。
    Bg,
}

/// 把 JSON 值直接喂进 hasher（2026-12-29）：不再 `Value::to_string()` 生成整份 500KB 字符串再 hash。
/// 对象键按字典序处理，保证同一份 JSON 不受 map 迭代顺序影响；数组保持顺序。
pub(crate) fn hash_json_into<H: Hasher>(v: &Value, h: &mut H) {
    match v {
        Value::Null => 0u8.hash(h),
        Value::Bool(b) => {
            1u8.hash(h);
            b.hash(h);
        }
        Value::Number(n) => {
            2u8.hash(h);
            if let Some(i) = n.as_i64() {
                0u8.hash(h);
                i.hash(h);
            } else if let Some(u) = n.as_u64() {
                1u8.hash(h);
                u.hash(h);
            } else {
                2u8.hash(h);
                n.as_f64().unwrap_or(0.0).to_bits().hash(h);
            }
        }
        Value::String(s) => {
            3u8.hash(h);
            s.hash(h);
        }
        Value::Array(a) => {
            4u8.hash(h);
            a.len().hash(h);
            for x in a {
                hash_json_into(x, h);
            }
        }
        Value::Object(m) => {
            5u8.hash(h);
            m.len().hash(h);
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            for k in keys {
                k.hash(h);
                if let Some(x) = m.get(k) {
                    hash_json_into(x, h);
                }
            }
        }
    }
}

pub(crate) fn hash_json_value(v: &Value) -> u64 {
    let mut h = DefaultHasher::new();
    hash_json_into(v, &mut h);
    h.finish()
}

impl ImgKind {
    pub fn parse(s: &str) -> Option<ImgKind> {
        match s {
            "thumb" => Some(ImgKind::Thumb),
            "preview" => Some(ImgKind::Preview),
            "overlay" => Some(ImgKind::Overlay),
            "bg" => Some(ImgKind::Bg),
            _ => None,
        }
    }
}

/// 解析好的计划快照（2026-12-29 优化）：以前 `set_snapshot` 把整份 JSON 克隆给 4 个渲染线程，
/// 每条线程各自 `to_string()` 算 hash、各自 `serde_json::from_value` 反序列化一份 `Plan`（307 页约 500KB×4 份）。
/// 现在只在调用线程算一次 hash、解析一次 `Plan`，各 worker 通过 `Arc` 共享同一份只读计划，改字/换页时不再重复解析。
struct PlanSnapshot {
    hash: u64,
    plan: Option<Arc<Plan>>,
}

enum Req {
    SetSnapshot(Arc<PlanSnapshot>),
    Render {
        kind: ImgKind,
        item: usize,
        page: usize,
        reply: oneshot::Sender<Result<Vec<u8>, String>>,
    },
    Meta {
        item: usize,
        page: usize,
        reply: oneshot::Sender<Result<Value, String>>,
    },
}

/// 缩略图专用渲染线程数：拆出独立 thumb worker 池并行出图，Preview/Overlay/Bg/Meta 仍走主线，不和缩略图抢。
/// 默认 2 条（≥4 逻辑核；2026-12-29 实测 16 核机器 3→2：缩略图仍并行出图，hc-console-ui-svc 压测后 183→158MB，
/// 翻页/编辑帧率不降）；`HC_UI_THUMB_WORKERS=1` 可关回单线程做对照。
fn thumb_worker_count() -> usize {
    if let Ok(v) = std::env::var("HC_UI_THUMB_WORKERS") {
        if let Ok(n) = v.trim().parse::<usize>() {
            return n.clamp(1, 6);
        }
    }
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    if cores >= 4 {
        2
    } else {
        1
    }
}

/// 协议层/命令层持有的句柄（Clone + Send + Sync）。
#[derive(Clone)]
pub struct PreviewService {
    /// 主线：Preview / Overlay / Bg / Meta（以及 SetSnapshot 广播）。
    tx: UnboundedSender<Req>,
    /// 缩略图 worker 池：Thumb 请求轮流分发（各自一份 Inner/StageRenderer/内存 LRU）。
    thumb_txs: Arc<Vec<UnboundedSender<Req>>>,
    next_thumb: Arc<AtomicUsize>,
    /// 上次广播的计划指纹：settings 变了但 plan 没变时直接跳过，不唤醒 4 条渲染线。
    last_plan_hash: Arc<Mutex<u64>>,
}

impl PreviewService {
    /// 起渲染线程（守护式：进程退出即回收）：1 条主线 + N 条缩略图 worker。
    pub fn spawn() -> PreviewService {
        let (tx, rx) = unbounded_channel::<Req>();
        let _ = std::thread::Builder::new()
            .name("hc-ui-preview".into())
            .spawn(move || render_thread(rx, false));
        let mut thumb_txs = Vec::new();
        for i in 0..thumb_worker_count() {
            let (ttx, trx) = unbounded_channel::<Req>();
            let _ = std::thread::Builder::new()
                .name(format!("hc-ui-thumb-{i}"))
                .spawn(move || render_thread(trx, true));
            thumb_txs.push(ttx);
        }
        PreviewService {
            tx,
            thumb_txs: Arc::new(thumb_txs),
            next_thumb: Arc::new(AtomicUsize::new(0)),
            last_plan_hash: Arc::new(Mutex::new(0)),
        }
    }

    /// 吃一份 `display.snapshot`（桥线程拿到快照就喂进来；plan 变了才重建 Plan 并清缓存）。
    /// 2026-12-29：hash 与 Plan 只在此处算/解析一次，所有渲染线程共享同一份 `Arc<Plan>`（不再各克隆/解析一份）。
    pub fn set_snapshot(&self, snap: &Value) {
        let pv = snap.get("plan").unwrap_or(&Value::Null);
        let hash = hash_json_value(pv);
        let hash = if hash == 0 { 1 } else { hash };
        let mut last = match self.last_plan_hash.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if *last == hash {
            return;
        }
        *last = hash;
        let plan = serde_json::from_value::<Plan>(pv.clone())
            .ok()
            .map(Arc::new);
        let ps = Arc::new(PlanSnapshot { hash, plan });
        let _ = self.tx.send(Req::SetSnapshot(ps.clone()));
        for t in self.thumb_txs.iter() {
            let _ = t.send(Req::SetSnapshot(ps.clone()));
        }
    }

    /// 选通道：Thumb 轮流给 thumb worker；其余（Preview/Overlay/Bg）走主线。
    fn route(&self, kind: ImgKind) -> &UnboundedSender<Req> {
        if !self.thumb_txs.is_empty() && kind == ImgKind::Thumb {
            let i = self.next_thumb.fetch_add(1, AtomicOrdering::Relaxed) % self.thumb_txs.len();
            return &self.thumb_txs[i];
        }
        &self.tx
    }

    /// 渲染一张 PNG（`hcimg` 协议用）。
    pub async fn render_png(
        &self,
        kind: ImgKind,
        item: usize,
        page: usize,
    ) -> Result<Vec<u8>, String> {
        let (reply, rx) = oneshot::channel();
        self.route(kind)
            .send(Req::Render {
                kind,
                item,
                page,
                reply,
            })
            .map_err(|_| "预览线程已退出".to_string())?;
        rx.await.map_err(|_| "预览线程无响应".to_string())?
    }

    /// 页预览元信息：`{kind:"image"|"video", slot:"item"|"bg"|"", videoSrc, hash, item, page}`。
    pub async fn meta(&self, item: usize, page: usize) -> Result<Value, String> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Req::Meta { item, page, reply })
            .map_err(|_| "预览线程已退出".to_string())?;
        rx.await.map_err(|_| "预览线程无响应".to_string())?
    }
}

fn render_thread(mut rx: UnboundedReceiver<Req>, warm: bool) {
    let mut inner = Inner::new();
    if warm {
        // thumb worker 起线程就初始化渲染器（DirectWrite 字体集合等），别让第一张缩略图请求替它买单
        let _ = inner.ensure_renderer();
    }
    while let Some(req) = rx.blocking_recv() {
        match req {
            Req::SetSnapshot(v) => inner.set_snapshot(&v),
            Req::Render {
                kind,
                item,
                page,
                reply,
            } => {
                let _ = reply.send(inner.render(kind, item, page));
            }
            Req::Meta { item, page, reply } => {
                let _ = reply.send(inner.meta(item, page));
            }
        }
    }
}

/// 渲染文档用的时间戳：缩略图是静态海报（不含视频帧），固定用 0 秒，
/// 否则 `doc_hash` 每秒都变 → 64 张 PNG LRU 与渲染缓存全部失效，页面墙滚回/每秒刷新都要重渲，越看越卡。
/// 预览/叠加层/编辑底图仍取当前秒（倒计时/时钟组件要跟真实时间走）。
fn render_now_ms(kind: ImgKind) -> i64 {
    match kind {
        ImgKind::Thumb => 0,
        _ => now_ms_sec(),
    }
}

/// 极简 LRU（按 (item,page,doc_hash) 存已编码 PNG）。
struct Lru {
    cap: usize,
    items: Vec<((usize, usize, u64), Vec<u8>)>,
}

impl Lru {
    fn new(cap: usize) -> Lru {
        Lru {
            cap,
            items: Vec::new(),
        }
    }
    fn get(&mut self, key: &(usize, usize, u64)) -> Option<Vec<u8>> {
        let pos = self.items.iter().position(|(k, _)| k == key)?;
        let e = self.items.remove(pos);
        let v = e.1.clone();
        self.items.push(e);
        Some(v)
    }
    fn put(&mut self, key: (usize, usize, u64), val: Vec<u8>) {
        self.items.retain(|(k, _)| *k != key);
        self.items.push((key, val));
        while self.items.len() > self.cap {
            self.items.remove(0);
        }
    }
}

struct Inner {
    renderer: Option<StageRenderer>,
    /// 与其它 worker 共享同一份只读计划（Arc），不再每线程各存一份深拷贝。
    plan: Option<Arc<Plan>>,
    plan_hash: u64,
    thumbs: Lru,
    previews: Lru,
    overlays: Lru,
    bgs: Lru,
    /// 海报磁盘缓存目录：外层 None=还没解析过；内层 None=解析失败/不可用（退化为纯内存缓存）。
    thumb_dir: Option<Option<PathBuf>>,
}

impl Inner {
    fn new() -> Inner {
        Inner {
            renderer: None,
            plan: None,
            plan_hash: 0,
            thumbs: Lru::new(THUMB_CAP),
            previews: Lru::new(PREVIEW_CAP),
            overlays: Lru::new(OVERLAY_CAP),
            bgs: Lru::new(BG_CAP),
            thumb_dir: None,
        }
    }

    /// 惰性解析 `<dataRoot>/thumbs-poster`（只解析一次；拿不到就不落盘，不影响出图）。
    fn thumb_disk_dir(&mut self) -> Option<PathBuf> {
        if self.thumb_dir.is_none() {
            let d = hc_base::paths::Paths::discover()
                .ok()
                .map(|p| p.data_root.join(THUMB_DISK_DIR));
            self.thumb_dir = Some(d);
        }
        self.thumb_dir.clone().flatten()
    }

    fn set_snapshot(&mut self, snap: &PlanSnapshot) {
        if snap.hash == self.plan_hash {
            return;
        }
        self.plan_hash = snap.hash;
        self.plan = snap.plan.clone();
        // 2026-12-25（V1 2 报告 §7.4）：plan 变了不再把 4 个 LRU 全清 —— 缓存键是 (item,page,doc_hash)，
        // doc_hash 含页面内容：改过的页 hash 变 → 自然 miss 重渲；没改的页 hash 不变 → 继续命中。
        // 旧写法一改字/一插页就全清（页面墙 60+ 张、预览/叠加层/底图全重渲）。旧条目留在容量有界的 LRU 里
        // 直到被新条目挤出（thumbs 72 / previews 8 / overlays 8 / bgs 4）。
    }

    /// 渲染器懒初始化（worker 预热/首次 doc_for 共用）。
    fn ensure_renderer(&mut self) -> Result<(), String> {
        if self.renderer.is_none() {
            match StageRenderer::new() {
                Ok(r) => self.renderer = Some(r),
                Err(e) => return Err(format!("渲染器初始化失败: {e}")),
            }
        }
        Ok(())
    }

    /// 当前 plan 下 (item,page) 的渲染文档 + 指纹；渲染器/计划懒初始化。now_ms 由调用方决定（缩略图固定 0，缓存跨秒稳定）。
    fn doc_for(
        &mut self,
        item: usize,
        page: usize,
        now_ms: i64,
    ) -> Result<(hc_stage::RenderDoc, u64), String> {
        self.ensure_renderer()?;
        let r = self
            .renderer
            .as_ref()
            .ok_or_else(|| "渲染器不可用".to_string())?;
        let plan = self
            .plan
            .as_ref()
            .ok_or_else(|| "尚未收到快照".to_string())?;
        let doc = r.build_doc(plan.as_ref(), item, page, now_ms);
        // 2026-12-25（V1 2 报告 §7）：静态页忽略 now_ms（否则 Preview/Overlay/Bg 的 LRU key 每秒失效、
        // 切页回来永远 miss 重解 PNG）；clock/timer/通知页面仍按秒变（doc_hash_stable 内部判断）。
        let h = StageRenderer::doc_hash_stable(&doc);
        Ok((doc, h))
    }

    fn render(&mut self, kind: ImgKind, item: usize, page: usize) -> Result<Vec<u8>, String> {
        let (doc, h) = self.doc_for(item, page, render_now_ms(kind))?;
        let key = (item, page, h);
        let disk = if kind == ImgKind::Thumb {
            self.thumb_disk_dir()
        } else {
            None
        };
        let disk_name = thumb_file_name(item, page, h);
        {
            let cache = match kind {
                ImgKind::Thumb => &mut self.thumbs,
                ImgKind::Preview => &mut self.previews,
                ImgKind::Overlay => &mut self.overlays,
                ImgKind::Bg => &mut self.bgs,
            };
            if let Some(png) = cache.get(&key) {
                return Ok(png);
            }
            // 磁盘命中也放回内存 LRU：本次运行里再切回来就不用读盘了
            if let Some(dir) = &disk {
                if let Some(png) = disk_thumb_load(dir, &disk_name) {
                    cache.put(key, png.clone());
                    return Ok(png);
                }
            }
        }
        let r = self
            .renderer
            .as_ref()
            .ok_or_else(|| "渲染器不可用".to_string())?;
        let bmp = match kind {
            ImgKind::Thumb => r.thumbnail_static(&doc),
            ImgKind::Preview => r.render_bitmap(&doc, hc_stage::PREVIEW_W, hc_stage::PREVIEW_H),
            ImgKind::Overlay => {
                r.render_overlay_bitmap(&doc, hc_stage::PREVIEW_W, hc_stage::PREVIEW_H)
            }
            ImgKind::Bg => {
                // W6a：只要背景（含压暗遮罩），文字/块/叠加图/倒计时/通知全清掉 —— 编辑画布把字块用 DOM 叠在上面
                let mut d = doc.clone();
                d.title = None;
                d.lines.clear();
                d.blocks.clear();
                d.images.clear();
                d.countdown_secs = None;
                d.notice = None;
                r.render_bitmap(&d, hc_stage::PREVIEW_W, hc_stage::PREVIEW_H)
            }
        }
        .map_err(|e| format!("渲染失败: {e}"))?;
        let png = encode_png(&bmp, kind == ImgKind::Overlay)?;
        {
            let cache = match kind {
                ImgKind::Thumb => &mut self.thumbs,
                ImgKind::Preview => &mut self.previews,
                ImgKind::Overlay => &mut self.overlays,
                ImgKind::Bg => &mut self.bgs,
            };
            cache.put(key, png.clone());
        }
        if let Some(dir) = &disk {
            disk_thumb_store(dir, &disk_name, &png);
        }
        Ok(png)
    }

    fn meta(&mut self, item: usize, page: usize) -> Result<Value, String> {
        let (doc, h) = self.doc_for(item, page, now_ms_sec())?;
        let mut kind = "image";
        let mut slot = "";
        let mut src = String::new();
        if let Some((s, raw)) = preview_video_src(&doc) {
            let remote = {
                let l = raw.trim().to_ascii_lowercase();
                l.starts_with("http://") || l.starts_with("https://")
            };
            let resolved: Option<String> = if remote {
                Some(raw.trim().to_string())
            } else {
                resolve_preview_video(&raw).map(|p| p.to_string_lossy().replace('\\', "/"))
            };
            if let Some(src_str) = resolved {
                kind = "video";
                slot = match s {
                    VideoSlot::Item => "item",
                    VideoSlot::Bg => "bg",
                };
                src = src_str;
            }
        }
        Ok(json!({
            "kind": kind,
            "slot": slot,
            "videoSrc": src,
            "hash": format!("{h:016x}"),
            "item": item,
            "page": page,
        }))
    }
}

/// 背景是不是图片（不是图片且非空 → 当视频背景，与 hc-display::media / 7.0 stage_view 同口径）。
pub(crate) fn is_image_ext(src: &str) -> bool {
    let ext = Path::new(src.trim())
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "jfif" | "jpe"
    )
}

/// 一页要播的视频源（与投影同口径）：视频节目 → Item 槽；动态背景视频 → Bg 槽；图片背景/无 → None。
fn preview_video_src(doc: &hc_stage::RenderDoc) -> Option<(VideoSlot, String)> {
    if doc.is_video {
        let s = doc.video_src.as_deref().unwrap_or("").trim();
        if !s.is_empty() {
            return Some((VideoSlot::Item, s.to_string()));
        }
    }
    let bg = doc.bg.trim();
    if !bg.is_empty() && !is_image_ext(bg) {
        return Some((VideoSlot::Bg, bg.to_string()));
    }
    None
}

/// 解析视频路径：绝对路径 / `assets/` 相对 → 旧版 `D:/date` 映射（同 hc-display::media::resolve_media）。
pub(crate) fn resolve_preview_video(src: &str) -> Option<PathBuf> {
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    let paths = hc_base::paths::Paths::discover().ok();
    if let Some(p) =
        hc_stage::draw::resolve_image(paths.as_ref().map(|p| p.assets_root.as_path()), src)
    {
        if p.is_file() {
            return Some(p);
        }
    }
    let paths = paths?;
    let alt = paths.normalize_media_path(src);
    if alt.is_file() {
        return Some(alt);
    }
    None
}

/// 取整到秒的时间戳：时间/倒计时组件用，避免同一秒内反复重渲（doc_hash 含 now_ms）。
fn now_ms_sec() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
        / 1000
        * 1000
}

/// BGRA（预乘）→ PNG。`straight_alpha=true`（叠加层）时反预乘成直通 alpha（浏览器 `<img>` 要直通）。
fn encode_png(bmp: &BgraBitmap, straight_alpha: bool) -> Result<Vec<u8>, String> {
    let n = (bmp.w as usize) * (bmp.h as usize);
    if bmp.data.len() != n * 4 {
        return Err("位图数据长度不符".into());
    }
    let mut rgba = Vec::with_capacity(n * 4);
    for px in bmp.data.chunks_exact(4) {
        let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else if straight_alpha && a < 255 {
            let a32 = a as u32;
            let un = |c: u8| ((c as u32 * 255 + a32 / 2) / a32).min(255) as u8;
            rgba.extend_from_slice(&[un(r), un(g), un(b), a]);
        } else {
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    let img = image::RgbaImage::from_raw(bmp.w, bmp.h, rgba).ok_or("PNG 尺寸不符")?;
    let mut buf = Vec::new();
    let mut cur = std::io::Cursor::new(&mut buf);
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut cur, image::ImageFormat::Png)
        .map_err(|e| format!("PNG 编码失败: {e}"))?;
    Ok(buf)
}

/* ---------------- 页面墙海报磁盘缓存（Thumb 专用，best-effort：任何 IO 失败都退化为当场重渲） ---------------- */

/// 海报缓存文件名：`t_<版本>_<item>_<page>_<doc_hash>.png`（内容指纹进了名字，改字/改样式自动换新文件）。
fn thumb_file_name(item: usize, page: usize, doc_hash: u64) -> String {
    format!("t_{THUMB_DISK_VER}_{item}_{page}_{doc_hash:016x}.png")
}

/// 读一张磁盘缓存海报；文件不存在/读失败/内容不是 PNG（损坏或半截）→ None（调用方重渲覆盖）。
fn disk_thumb_load(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(dir.join(name)).ok()?;
    if bytes.len() > 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some(bytes)
    } else {
        None
    }
}

/// 写一张磁盘缓存海报（先写唯一临时名再改名，避免半截文件被当成命中、避免多 worker 写同一个 .tmp）；每写若干次顺手修剪旧文件。
fn disk_thumb_store(dir: &Path, name: &str, png: &[u8]) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let dst = dir.join(name);
    if dst.exists() {
        return; // 名字带 doc_hash：已存在就是同一张图
    }
    let seq = THUMB_TMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    let tmp = dir.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    if std::fs::write(&tmp, png).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    if std::fs::rename(&tmp, &dst).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    let n = THUMB_DISK_PUTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if n % THUMB_DISK_PRUNE_EVERY == 0 {
        prune_thumb_dir(dir, THUMB_DISK_MAX);
    }
}

/// 只修剪本缓存自己的 `t_*.png`：按修改时间从最旧删到只剩 `max` 张；别的文件一律不碰。
fn prune_thumb_dir(dir: &Path, max: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name();
        let s = name.to_string_lossy();
        if !(s.starts_with("t_") && s.ends_with(".png")) {
            continue;
        }
        let mt = e
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        files.push((mt, e.path()));
    }
    if files.len() <= max {
        return;
    }
    files.sort_by_key(|a| a.0);
    let remove = files.len() - max;
    for (_, p) in files.into_iter().take(remove) {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan_snapshot(v: &Value) -> PlanSnapshot {
        let pv = v.get("plan").cloned().unwrap_or(Value::Null);
        let h = hash_json_value(&pv);
        let h = if h == 0 { 1 } else { h };
        PlanSnapshot {
            hash: h,
            plan: serde_json::from_value::<Plan>(pv).ok().map(Arc::new),
        }
    }

    fn test_service() -> (
        PreviewService,
        UnboundedReceiver<Req>,
        UnboundedReceiver<Req>,
        UnboundedReceiver<Req>,
    ) {
        let (mtx, mrx) = unbounded_channel::<Req>();
        let (t0, r0) = unbounded_channel::<Req>();
        let (t1, r1) = unbounded_channel::<Req>();
        let svc = PreviewService {
            tx: mtx,
            thumb_txs: Arc::new(vec![t0, t1]),
            next_thumb: Arc::new(AtomicUsize::new(0)),
            last_plan_hash: Arc::new(Mutex::new(0)),
        };
        (svc, mrx, r0, r1)
    }

    #[test]
    fn img_kind_parses_routes_and_rejects_others() {
        assert_eq!(ImgKind::parse("thumb"), Some(ImgKind::Thumb));
        assert_eq!(ImgKind::parse("preview"), Some(ImgKind::Preview));
        assert_eq!(ImgKind::parse("overlay"), Some(ImgKind::Overlay));
        assert_eq!(ImgKind::parse("bg"), Some(ImgKind::Bg));
        assert_eq!(ImgKind::parse("live"), None);
        assert_eq!(ImgKind::parse("../etc"), None);
    }

    #[test]
    fn thumb_routes_round_robin_over_workers_others_stay_on_main() {
        // 2026-12-28：Thumb 轮流进各 thumb worker；Preview/Overlay/Bg 仍走主线，不和缩略图抢。
        let (svc, mut mrx, mut r0, mut r1) = test_service();
        let mk = |kind: ImgKind, page: usize| Req::Render {
            kind,
            item: 0,
            page,
            reply: oneshot::channel().0,
        };
        svc.route(ImgKind::Thumb)
            .send(mk(ImgKind::Thumb, 0))
            .unwrap();
        svc.route(ImgKind::Thumb)
            .send(mk(ImgKind::Thumb, 1))
            .unwrap();
        svc.route(ImgKind::Thumb)
            .send(mk(ImgKind::Thumb, 2))
            .unwrap();
        svc.route(ImgKind::Preview)
            .send(mk(ImgKind::Preview, 0))
            .unwrap();
        svc.route(ImgKind::Overlay)
            .send(mk(ImgKind::Overlay, 0))
            .unwrap();
        svc.route(ImgKind::Bg).send(mk(ImgKind::Bg, 0)).unwrap();
        let count = |rx: &mut UnboundedReceiver<Req>| {
            let mut n = 0;
            while rx.try_recv().is_ok() {
                n += 1;
            }
            n
        };
        assert_eq!(count(&mut r0), 2, "第 0、2 张缩略图应轮到 worker0");
        assert_eq!(count(&mut r1), 1, "第 1 张缩略图应轮到 worker1");
        assert_eq!(count(&mut mrx), 3, "Preview/Overlay/Bg 应走主线");
        assert_eq!(svc.next_thumb.load(AtomicOrdering::Relaxed), 3);
    }

    #[test]
    fn thumb_worker_count_is_sane() {
        let n = thumb_worker_count();
        assert!((1..=6).contains(&n), "缩略图 worker 数应在 1..=6，实得 {n}");
    }

    #[test]
    fn hash_json_is_key_order_stable_and_detects_value_change() {
        let a = json!({"a": 1, "b": [1, 2, {"x": "y"}], "c": null});
        let b = json!({"c": null, "b": [1, 2, {"x": "y"}], "a": 1});
        assert_eq!(hash_json_value(&a), hash_json_value(&b));
        assert_ne!(
            hash_json_value(&a),
            hash_json_value(&json!({"a": 1, "b": [1, 3, {"x": "y"}], "c": null}))
        );
        assert_ne!(hash_json_value(&json!(1)), hash_json_value(&json!("1")));
    }

    #[test]
    fn set_snapshot_broadcasts_one_shared_plan_and_skips_unchanged_plan() {
        // 2026-12-29：plan 快照只解析一次，主线+各缩略图 worker 拿到同一份 Arc<Plan>；settings 变而 plan 不变不广播。
        let (svc, mut mrx, mut r0, mut r1) = test_service();
        let mut plan_a = Plan {
            name: "场次A".into(),
            ..Default::default()
        };
        plan_a.updated = json!(1);
        let snap_a = json!({"plan": plan_a, "settings": {"scale": 1}});
        svc.set_snapshot(&snap_a);
        let take = |rx: &mut UnboundedReceiver<Req>| match rx.try_recv() {
            Ok(Req::SetSnapshot(ps)) => ps,
            _ => panic!("应收到 SetSnapshot"),
        };
        let ma = take(&mut mrx);
        let wa = take(&mut r0);
        let wb = take(&mut r1);
        assert!(
            Arc::ptr_eq(&ma, &wa) && Arc::ptr_eq(&ma, &wb),
            "各 worker 应共享同一份 PlanSnapshot"
        );
        let pa = ma.plan.as_ref().expect("Plan 应解析成功");
        assert_eq!(pa.name, "场次A");
        assert!(Arc::ptr_eq(pa, wa.plan.as_ref().unwrap()));

        // settings 变了、plan 没变：不广播
        let snap_a2 = json!({"plan": plan_a, "settings": {"scale": 2}});
        svc.set_snapshot(&snap_a2);
        assert!(mrx.try_recv().is_err());
        assert!(r0.try_recv().is_err());
        assert!(r1.try_recv().is_err());

        // plan 变了：重新广播一份新快照
        let plan_b = Plan {
            name: "场次B".into(),
            updated: json!(2),
            ..Default::default()
        };
        svc.set_snapshot(&json!({"plan": plan_b, "settings": {"scale": 2}}));
        let mb = take(&mut mrx);
        assert_eq!(mb.plan.as_ref().unwrap().name, "场次B");
        let _ = take(&mut r0);
        let _ = take(&mut r1);
    }

    #[test]
    fn lru_evicts_oldest_and_moves_hit_to_back() {
        let mut l = Lru::new(2);
        l.put((0, 0, 1), vec![1]);
        l.put((0, 1, 1), vec![2]);
        assert_eq!(l.get(&(0, 0, 1)), Some(vec![1]));
        l.put((0, 2, 1), vec![3]); // 淘汰最久未用的 (0,1,1)
        assert_eq!(l.get(&(0, 1, 1)), None);
        assert_eq!(l.get(&(0, 0, 1)), Some(vec![1]));
        assert_eq!(l.get(&(0, 2, 1)), Some(vec![3]));
    }

    #[test]
    fn plan_change_keeps_lru_entries_keyed_by_doc_hash() {
        // §7.4：plan 变（改字/插页）不清空 LRU —— 键含 doc_hash，改过的页自会 miss，没改的页继续命中。
        let mut inner = Inner::new();
        inner.thumbs.put((0, 0, 111), vec![9]);
        inner.previews.put((1, 2, 222), vec![8]);
        let plan = Plan {
            name: "场次A".into(),
            ..Default::default()
        };
        inner.set_snapshot(&plan_snapshot(&json!({"plan": plan})));
        assert_eq!(
            inner.thumbs.get(&(0, 0, 111)),
            Some(vec![9]),
            "换 plan 后旧键（未改页）仍在缓存里"
        );
        assert_eq!(inner.previews.get(&(1, 2, 222)), Some(vec![8]));
        // plan 真变了（plan_hash 更新）：确认 snapshot 被重新解析了
        let mut plan2 = plan.clone();
        plan2.name = "场次B".into();
        inner.set_snapshot(&plan_snapshot(&json!({"plan": plan2})));
        assert_eq!(inner.plan.as_ref().map(|p| p.name.as_str()), Some("场次B"));
        assert_eq!(
            inner.thumbs.get(&(0, 0, 111)),
            Some(vec![9]),
            "换 plan 不应清空缓存"
        );
    }

    #[test]
    fn thumb_doc_time_is_frozen_so_cache_survives_each_second() {
        // 页面墙缩略图缓存键含 doc_hash；旧实现每秒取 now_ms_sec → 每秒失效 → 滚回/刷新反复重渲卡顿。
        assert_eq!(render_now_ms(ImgKind::Thumb), 0);
        assert!(render_now_ms(ImgKind::Preview) > 0);
        assert!(render_now_ms(ImgKind::Overlay) > 0);
        assert!(render_now_ms(ImgKind::Bg) > 0);
    }

    #[test]
    fn png_roundtrip_and_unpremultiply() {
        // 2×1：像素0=全透明；像素1=预乘黑(alpha 128) → 直通后仍是黑 RGB 0, alpha 128
        let bmp = BgraBitmap {
            w: 2,
            h: 1,
            data: vec![10, 20, 30, 0, 0, 0, 0, 128],
        };
        let png = encode_png(&bmp, true).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (2, 1));
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 0, 0, 128]);
        // 预乘白 (200,200,200,200) → 直通 ≈ 255
        let bmp2 = BgraBitmap {
            w: 1,
            h: 1,
            data: vec![100, 100, 100, 100],
        };
        let img2 = image::load_from_memory(&encode_png(&bmp2, true).unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(img2.get_pixel(0, 0).0, [255, 255, 255, 100]);
    }

    #[test]
    fn thumb_disk_roundtrip_and_corrupt_file_is_ignored() {
        let dir = std::env::temp_dir().join(format!("hc-thumb-cache-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let name = thumb_file_name(16, 26, 0xabcd_ef01_2345_6789);
        assert!(name.starts_with("t_v1_16_26_"));
        assert!(
            disk_thumb_load(&dir, &name).is_none(),
            "目录不存在 → 未命中"
        );
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4, 5];
        disk_thumb_store(&dir, &name, &png);
        assert_eq!(disk_thumb_load(&dir, &name), Some(png.clone()));
        // 同名再写一次：不覆盖已有内容、不报错
        disk_thumb_store(&dir, &name, &[9, 9]);
        assert_eq!(disk_thumb_load(&dir, &name), Some(png));
        // 损坏/半截文件不当命中
        let bad = thumb_file_name(0, 0, 7);
        std::fs::write(dir.join(&bad), b"not a png").unwrap();
        assert!(disk_thumb_load(&dir, &bad).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_thumb_dir_keeps_newest_png_and_leaves_foreign_files() {
        let dir = std::env::temp_dir().join(format!("hc-thumb-cache-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let base = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
        let mut names = Vec::new();
        for k in 0..8u64 {
            let name = thumb_file_name(k as usize, 0, k);
            let f = std::fs::File::create(dir.join(&name)).unwrap();
            f.set_modified(base + std::time::Duration::from_secs(k * 10))
                .unwrap();
            names.push(name);
        }
        std::fs::write(dir.join("keep.txt"), b"x").unwrap();
        prune_thumb_dir(&dir, 5);
        for (k, n) in names.iter().enumerate() {
            assert_eq!(
                dir.join(n).exists(),
                k >= 3,
                "最旧 3 张该删、最新 5 张该留: {n}"
            );
        }
        assert!(dir.join("keep.txt").exists(), "别的不属于缓存的文件不能动");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thumb_render_writes_disk_cache_and_next_instance_reuses_it() {
        // 端到端（渲染线程内部）：真渲一张 320×180 海报 → 落盘 → 换一个新 Inner（模拟重启、内存 LRU 空）
        // 同一磁盘目录再取同一张：不重渲也能拿到一模一样的 PNG 字节。
        let dir = std::env::temp_dir().join(format!("hc-thumb-cache-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let plan: Plan = match serde_json::from_value(json!({
            "name": "缓存测试",
            "items": [{"type": "text", "name": "第一页", "lines": ["哈利路亚"]}]
        })) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("跳过：当前 hc-model 无法从最小 JSON 建 Plan: {e}");
                return;
            }
        };
        let snap = json!({"plan": plan});
        let mut a = Inner::new();
        a.thumb_dir = Some(Some(dir.clone()));
        a.set_snapshot(&plan_snapshot(&snap));
        let png1 = match a.render(ImgKind::Thumb, 0, 0) {
            Ok(p) => p,
            Err(e) => {
                // 测试机没装私有字体等环境时渲染器起不来：不把环境问题当缓存逻辑失败
                eprintln!("跳过：测试环境无法初始化渲染器: {e}");
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
        };
        assert!(png1.starts_with(&[0x89, b'P', b'N', b'G']));
        let files: Vec<String> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| n.starts_with("t_") && n.ends_with(".png"))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(files.len(), 1, "首渲应落盘 1 张海报: {files:?}");

        let mut b = Inner::new();
        b.thumb_dir = Some(Some(dir.clone()));
        b.set_snapshot(&plan_snapshot(&snap));
        let png2 = b
            .render(ImgKind::Thumb, 0, 0)
            .expect("第二次应命中磁盘缓存");
        assert_eq!(png1, png2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
