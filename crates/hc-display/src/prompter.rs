//! P8-2 第三刀：HDMI 第二外接显示器「提词屏」窗口。
//!
//! 独立窗口、独立进程（`hc-prompter-svc`）：**不订阅 `DisplayCmd` 广播、不碰 plan / 主投影光标 / prompter-state.json**；
//! 只读 `data/prompter-script.json`（+`.bak` 容错）+ `data/prompter-independent.json`（独立翻页）+ `prompter-state.json`（只取 itemName）；
//! 窗口内方向键/空格翻页时**只写 `prompter-independent.json`**（与 LAN 页共用同一份提词稿与翻页进度，主投影完全不受影响）。
//!
//! 排版：黑底白字居中，主段文字二分最大字号铺满屏幕（宽 ≤94%、高 ≤76%，不强制断字），底部小字显示「下一段」，左上角页码。

use hc_model::{Block, Style};
use hc_stage::{RenderDoc, StageRenderer};
use serde_json::{json, Value};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

pub const FILE_SCRIPT: &str = "prompter-script.json";
pub const FILE_INDEP: &str = "prompter-independent.json";
pub const FILE_STATE: &str = "prompter-state.json";

/// 提词屏启动参数。
#[derive(Debug, Clone)]
pub struct ScreenOpts {
    pub data_dir: PathBuf,
    /// 第几块显示器（0=主屏，按系统枚举顺序；越界回落 0）。
    pub monitor: usize,
    /// true=铺满所选显示器（置顶无边框）；false=960×540 窗口居中放到该显示器。
    pub fullscreen: bool,
    /// Some → 离屏渲一帧 BMP 后返回（测试/冒烟用，不开窗口）。
    pub offscreen: Option<PathBuf>,
}

/// 提词器当前页视图（与 `hc-service::lan` 的 `state_view` 取同样三个文件，独立实现以免 display→service 耦合）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrompterView {
    pub page_index: i64,
    pub page_total: i64,
    pub current: String,
    pub next: String,
    pub item_name: String,
    pub revision: i64,
}

impl PrompterView {
    /// 内容指纹：任一字段或窗口尺寸变了才重绘。
    pub fn sig(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.page_index.hash(&mut h);
        self.page_total.hash(&mut h);
        self.current.hash(&mut h);
        self.next.hash(&mut h);
        self.item_name.hash(&mut h);
        self.revision.hash(&mut h);
        h.finish()
    }
}

fn bak_of(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(".bak");
    PathBuf::from(s)
}

/// 容错读 JSON：主文件缺失/损坏回落 `.bak` → None。
fn read_json(path: &Path) -> Option<Value> {
    for p in [path.to_path_buf(), bak_of(path)] {
        if let Ok(t) = std::fs::read_to_string(&p) {
            if let Ok(v) = serde_json::from_str::<Value>(&t) {
                return Some(v);
            }
        }
    }
    None
}

/// 原子写 JSON（tmp + fsync → 旧文件留 `.bak` → rename）。
fn write_json_atomic(path: &Path, value: &Value) -> std::io::Result<()> {
    use std::io::Write;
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
        let _ = std::fs::copy(path, bak_of(path));
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn now_iso() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// 读提词器当前页（独立稿 + 独立翻页，clamp 到有效页；不读 plan）。
pub fn read_view(data_dir: &Path) -> PrompterView {
    let script = read_json(&data_dir.join(FILE_SCRIPT)).unwrap_or_else(|| json!({}));
    let pages: Vec<String> = script
        .get("pages")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|p| p.as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    let total = pages.len() as i64;
    let raw_idx = read_json(&data_dir.join(FILE_INDEP))
        .and_then(|v| v.get("pageIndex").and_then(Value::as_i64))
        .unwrap_or(0);
    let idx = raw_idx.clamp(0, (total - 1).max(0));
    let item_name = read_json(&data_dir.join(FILE_STATE))
        .and_then(|v| v.get("itemName").and_then(Value::as_str).map(String::from))
        .unwrap_or_default();
    PrompterView {
        page_index: idx,
        page_total: total.max(1),
        current: pages.get(idx as usize).cloned().unwrap_or_default(),
        next: pages.get(idx as usize + 1).cloned().unwrap_or_default(),
        item_name,
        revision: script.get("revision").and_then(Value::as_i64).unwrap_or(0),
    }
}

/// 翻页：**只写 `prompter-independent.json`**（clamp 不循环），返回新页下标。
/// 不写 `prompter-script.json`、不写 `prompter-state.json`、不碰 plan / 主投影。
pub fn step_independent(data_dir: &Path, dir: i64) -> i64 {
    let v = read_view(data_dir);
    let next = (v.page_index + dir).clamp(0, (v.page_total - 1).max(0));
    let old = read_json(&data_dir.join(FILE_INDEP)).unwrap_or_else(|| json!({}));
    let sub = old.get("subIndex").and_then(Value::as_i64).unwrap_or(0);
    let _ = write_json_atomic(
        &data_dir.join(FILE_INDEP),
        &json!({"pageIndex": next, "subIndex": sub, "updated": now_iso()}),
    );
    next
}

// ---------- 文档构建（字号自适应铺满） ----------

const FONT: &str = "Microsoft YaHei";

#[allow(clippy::too_many_arguments)]
fn text_json(
    text: &str,
    x: f64,
    y: f64,
    w: f64,
    fs: f64,
    color: &str,
    align: &str,
    lh: f64,
    bold: bool,
) -> Value {
    json!({
        "type": "text", "x": x, "y": y, "w": w, "fs": fs, "color": color, "font": FONT,
        "align": align, "lh": lh, "bold": bold, "shadow": false, "text": text
    })
}

fn main_text_json(text: &str, fs: f64) -> Value {
    text_json(text, 3.0, 6.0, 94.0, fs, "#ffffff", "center", 1.18, true)
}

/// 主段字号（cqw = 舞台宽 1%）：二分最大字号，使文字宽 ≤94% 舞台宽、高 ≤ `avail_h` 舞台像素（铺满屏幕不溢出）。
pub fn fit_main_fs(renderer: &StageRenderer, text: &str, stage_w: f32, avail_h: f32) -> f32 {
    let base = RenderDoc::default();
    let avail_w = stage_w * 0.94;
    let metrics = |fs: f32| -> Option<(f32, f32)> {
        let v = main_text_json(text, fs as f64);
        let b = Block::from_value(v)?;
        let bw = (b.w() / 100.0 * stage_w).max(1.0);
        let layout =
            hc_stage::text::block_layout(renderer.fonts(), &base, &b, text, stage_w, bw).ok()?;
        let info = hc_stage::text::layout_info(&layout, fs * stage_w / 100.0).ok()?;
        Some((info.width, info.height))
    };
    let (mut lo, mut hi) = (1.0_f32, 16.0_f32);
    let mut best = lo;
    for _ in 0..16 {
        let mid = (lo + hi) / 2.0;
        match metrics(mid) {
            Some((w, h)) if w <= avail_w && h <= avail_h => {
                best = mid;
                lo = mid;
            }
            _ => hi = mid,
        }
    }
    (best * 100.0).round() / 100.0
}

/// 由提词器视图构建舞台文档（w×h = 窗口客户区像素；字体比例按窗口比例换算，任何宽高比都铺满）。
pub fn build_doc(view: &PrompterView, renderer: &StageRenderer, w: f32, h: f32) -> RenderDoc {
    let sw = 1920.0_f32;
    let aspect = if w > 1.0 {
        (h / w).clamp(0.3, 1.5)
    } else {
        9.0 / 16.0
    };
    let avail_h = sw * aspect * 0.76;
    let empty = view.current.is_empty();
    let text = if empty {
        "（空白页）".to_string()
    } else {
        view.current.clone()
    };
    let fs = fit_main_fs(renderer, &text, sw, avail_h);
    let mut blocks = vec![main_text_json(&text, fs as f64)];
    if !view.next.is_empty() {
        let next_text = format!("下一段：{}", view.next);
        blocks.push(text_json(
            &next_text, 5.0, 85.0, 90.0, 1.7, "#8a8f98", "center", 1.3, false,
        ));
    }
    blocks.push(text_json(
        &format!("{} / {}", view.page_index + 1, view.page_total),
        2.5,
        2.5,
        20.0,
        1.5,
        "#6b7280",
        "left",
        1.2,
        false,
    ));
    RenderDoc {
        role: "free".to_string(),
        item_name: view.item_name.clone(),
        page_index: view.page_index.max(0) as usize,
        page_count: view.page_total.max(1) as usize,
        bg_color: "#000000".to_string(),
        dim: 0.0,
        style: Style::default(),
        title_style: Style::default(),
        title: None,
        lines: Vec::new(),
        blocks: blocks
            .into_iter()
            .filter_map(|v| Block::from_value(v.clone()))
            .collect(),
        ..Default::default()
    }
}

// ---------- Win32 窗口（独立窗口类，与主投影窗互不相干） ----------

/// 待处理的翻页步数（窗口过程写，主循环 40ms 内取走）。
static PENDING_STEP: AtomicI32 = AtomicI32::new(0);

unsafe extern "system" fn wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_SPACE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, DestroyWindow, PostQuitMessage, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
        WM_PAINT,
    };
    match msg {
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if vk == VK_RIGHT.0 || vk == VK_SPACE.0 || vk == VK_NEXT.0 {
                PENDING_STEP.fetch_add(1, Ordering::SeqCst);
                LRESULT(0)
            } else if vk == VK_LEFT.0 || vk == VK_PRIOR.0 {
                PENDING_STEP.fetch_add(-1, Ordering::SeqCst);
                LRESULT(0)
            } else if vk == VK_HOME.0 {
                PENDING_STEP.store(i32::MIN / 2, Ordering::SeqCst);
                LRESULT(0)
            } else if vk == VK_ESCAPE.0 {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn create_window(
    title: &str,
    w: i32,
    h: i32,
) -> windows::core::Result<windows::Win32::Foundation::HWND> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HINSTANCE, HMODULE, HWND};
    use windows::Win32::Graphics::Gdi::HBRUSH;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, RegisterClassExW, CS_HREDRAW, CS_VREDRAW, HMENU, WINDOW_EX_STYLE,
        WNDCLASSEXW, WS_POPUP, WS_VISIBLE,
    };
    let cls: Vec<u16> = "HcPrompterScreenWindow"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: 宽字符串存活至调用结束；类与窗口均在 UI 线程创建。
    unsafe {
        let hmod: HMODULE = GetModuleHandleW(None)?;
        let hinst = HINSTANCE(hmod.0);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR::from_raw(cls.as_ptr()),
            hIconSm: Default::default(),
        };
        let _ = RegisterClassExW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR::from_raw(cls.as_ptr()),
            PCWSTR::from_raw(title.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            120,
            120,
            w,
            h,
            HWND::default(),
            HMENU::default(),
            hinst,
            None::<*const core::ffi::c_void>,
        )
    }
}

/// 枚举第 `index` 块显示器的整屏矩形（同 hc-display `monitor_rect`；越界 → None）。
fn monitor_rect(index: usize) -> Option<windows::Win32::Foundation::RECT> {
    use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    struct Ctx {
        idx: usize,
        cur: usize,
        rect: Option<RECT>,
    }
    unsafe extern "system" fn cb(hmon: HMONITOR, _hdc: HDC, _rc: *mut RECT, lp: LPARAM) -> BOOL {
        // SAFETY: lp 指向调用栈上的 Ctx，回调期间存活。
        let ctx = unsafe { &mut *(lp.0 as *mut Ctx) };
        if ctx.cur == ctx.idx {
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
                ctx.rect = Some(mi.rcMonitor);
            }
        }
        ctx.cur += 1;
        BOOL(1)
    }
    let mut ctx = Ctx {
        idx: index,
        cur: 0,
        rect: None,
    };
    // SAFETY: 回调与 lp 在调用期间均有效。
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(cb),
            LPARAM(&mut ctx as *mut Ctx as isize),
        );
    }
    ctx.rect
}

/// 把提词屏窗口放到第 `monitor` 块显示器上（全屏铺满置顶 / 或 960×540 居中窗口）。
fn place_on_monitor(hwnd: windows::Win32::Foundation::HWND, monitor: usize, fullscreen: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_SHOWWINDOW,
    };
    // SAFETY: hwnd 为本线程创建的窗口。
    unsafe {
        if let Some(rc) = monitor_rect(monitor).or_else(|| monitor_rect(0)) {
            let mw = rc.right - rc.left;
            let mh = rc.bottom - rc.top;
            if fullscreen {
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, rc.left, rc.top, mw, mh, SWP_SHOWWINDOW);
            } else {
                let w = 960.min(mw);
                let h = 540.min(mh);
                let x = rc.left + (mw - w) / 2;
                let y = rc.top + (mh - h) / 2;
                let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            }
        }
    }
}

fn client_size(hwnd: windows::Win32::Foundation::HWND) -> (u32, u32) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut rc = RECT::default();
    // SAFETY: hwnd 有效，rc 在栈上。
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
        (
            (rc.right - rc.left).max(0) as u32,
            (rc.bottom - rc.top).max(0) as u32,
        )
    } else {
        (0, 0)
    }
}

/// 跑提词屏：离屏出图（`offscreen=Some`）或开窗口循环（Esc 关闭；←→/空格/PageUp·PageDown/Home 翻页）。
pub fn run_screen(opts: ScreenOpts) -> Result<(), String> {
    let renderer = StageRenderer::new().map_err(|e| e.to_string())?;
    if let Some(out) = &opts.offscreen {
        let view = read_view(&opts.data_dir);
        let (w, h) = (1280_u32, 720_u32);
        let doc = build_doc(&view, &renderer, w as f32, h as f32);
        let bmp = renderer
            .render_bitmap(&doc, w, h)
            .map_err(|e| e.to_string())?;
        match crate::write_bmp(out, &bmp) {
            // 写完硬退出（同 hc-display 离屏路径）：用 D2D 后走 ExitProcess/atexit 卸载会偶发卡死（尤其 stdout 被重定向时）
            Ok(()) => crate::hard_exit(0),
            Err(e) => {
                eprintln!("hc-prompter-svc: {e}");
                crate::hard_exit(1);
            }
        }
    }
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, ShowWindow, TranslateMessage, MSG, PM_REMOVE, SW_SHOW,
        WM_QUIT,
    };
    let hwnd = create_window("HC投影控制台 - 提词屏", 960, 540)
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
    // SAFETY: 窗口在本线程创建，消息泵同线程。
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    place_on_monitor(hwnd, opts.monitor, opts.fullscreen);
    let mut last_sig = 0_u64;
    let mut last_size = (0_u32, 0_u32);
    let mut last_draw: Option<Instant> = None;
    loop {
        // SAFETY: 消息泵与窗口同线程。
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return Ok(());
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let step = PENDING_STEP.swap(0, Ordering::SeqCst);
        if step != 0 {
            if step == i32::MIN / 2 {
                let v = read_view(&opts.data_dir);
                let _ = step_independent(&opts.data_dir, -v.page_index);
            } else {
                let _ = step_independent(&opts.data_dir, step as i64);
            }
        }
        let view = read_view(&opts.data_dir);
        let size = client_size(hwnd);
        let sig = view.sig() ^ ((size.0 as u64) << 32) ^ size.1 as u64;
        let due = last_draw
            .map(|t| t.elapsed() > Duration::from_millis(800))
            .unwrap_or(true);
        if sig != last_sig || size != last_size || due {
            if size.0 > 1 && size.1 > 1 {
                let doc = build_doc(&view, &renderer, size.0 as f32, size.1 as f32);
                let _ = renderer.render_hwnd(hwnd.0 as isize, &doc, size.0, size.1);
            }
            last_sig = sig;
            last_size = size;
            last_draw = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hc-prompter-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn seed(dir: &Path, pages: &[&str], indep: i64) {
        write_json_atomic(
            &dir.join(FILE_SCRIPT),
            &json!({"version":1,"revision":7,"updated":"2026-12-20T00:00:00Z","pages":pages}),
        )
        .unwrap();
        write_json_atomic(
            &dir.join(FILE_INDEP),
            &json!({"pageIndex": indep, "subIndex": 0, "updated":"2026-12-20T00:00:00Z"}),
        )
        .unwrap();
        write_json_atomic(
            &dir.join(FILE_STATE),
            &json!({"itemIndex": 19, "itemName": "如你", "pageIndex": 6}),
        )
        .unwrap();
    }

    #[test]
    fn view_reads_clamps_and_falls_back_to_bak() {
        let d = tmp_dir("view");
        seed(&d, &["第一页", "第二页", "第三页"], 1);
        let v = read_view(&d);
        assert_eq!((v.page_index, v.page_total), (1, 3));
        assert_eq!(v.current, "第二页");
        assert_eq!(v.next, "第三页");
        assert_eq!(v.item_name, "如你");
        assert_eq!(v.revision, 7);
        // 独立翻页越界 → clamp 到最后一页
        write_json_atomic(&d.join(FILE_INDEP), &json!({"pageIndex": 99})).unwrap();
        let v = read_view(&d);
        assert_eq!(v.page_index, 2);
        assert_eq!(v.current, "第三页");
        assert_eq!(v.next, "");
        // 主文件写坏 → 回落 .bak（上一版：pageIndex 1）
        let sf = d.join(FILE_SCRIPT);
        // 再存一版 3 页稿 → 上一版（3 页）进 .bak
        write_json_atomic(
            &sf,
            &json!({"version":1,"revision":8,"updated":"2026-12-20T00:00:01Z","pages":["新一","新二","新三"]}),
        )
        .unwrap();
        assert!(bak_of(&sf).exists());
        std::fs::write(&sf, b"{broken").unwrap();
        let v = read_view(&d);
        assert_eq!(v.page_total, 3, "从 .bak 读回稿件");
        // 全坏 → 空白 1 页，不 panic
        std::fs::write(&sf, b"{broken").unwrap();
        std::fs::write(bak_of(&sf), b"bad").unwrap();
        let v = read_view(&d);
        assert_eq!((v.page_index, v.page_total), (0, 1));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn step_writes_only_independent_file_and_never_wraps() {
        let d = tmp_dir("step");
        seed(&d, &["甲", "乙", "丙"], 0);
        let script_before = std::fs::read(d.join(FILE_SCRIPT)).unwrap();
        let state_before = std::fs::read(d.join(FILE_STATE)).unwrap();
        assert_eq!(step_independent(&d, 1), 1);
        assert_eq!(read_view(&d).current, "乙");
        assert_eq!(step_independent(&d, 5), 2, "到底 clamp 2 不循环");
        assert_eq!(step_independent(&d, 1), 2);
        assert_eq!(step_independent(&d, -9), 0, "到顶 clamp 0 不循环");
        // 只动 prompter-independent.json：稿件 / prompter-state.json（主投影）一个字节都不变
        assert_eq!(std::fs::read(d.join(FILE_SCRIPT)).unwrap(), script_before);
        assert_eq!(std::fs::read(d.join(FILE_STATE)).unwrap(), state_before);
        let indep: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join(FILE_INDEP)).unwrap()).unwrap();
        assert_eq!(indep["pageIndex"], 0);
        assert!(indep["updated"].as_str().unwrap().ends_with('Z'));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn fit_fills_screen_and_render_draws_white_text_on_black() {
        let r = StageRenderer::new().unwrap();
        // 短文字字号应比长文字大（铺满屏幕）
        let view_short = PrompterView {
            page_index: 0,
            page_total: 1,
            current: "主爱世人".into(),
            next: String::new(),
            item_name: String::new(),
            revision: 1,
        };
        let long_text: String =
            "主爱世人甚至将他的独生子赐给他们叫一切信他的不至灭亡反得永生".repeat(2);
        let view_long = PrompterView {
            current: long_text.clone(),
            ..view_short.clone()
        };
        let doc_s = build_doc(&view_short, &r, 1280.0, 720.0);
        let doc_l = build_doc(&view_long, &r, 1280.0, 720.0);
        let fss = doc_s.blocks[0].fs();
        let fsl = doc_l.blocks[0].fs();
        assert!(fss > fsl * 2.0, "短文字字号应远大于长文字: {fss} vs {fsl}");
        assert!(fss <= 16.0 && fsl >= 1.0);
        // 主文字确实不超过 76% 高度、94% 宽度（不溢出屏幕）
        for (doc, text) in [(&doc_s, "主爱世人"), (&doc_l, long_text.as_str())] {
            let b = &doc.blocks[0];
            let sw = 1920.0_f32;
            let bw = b.w() / 100.0 * sw;
            let layout =
                hc_stage::text::block_layout(r.fonts(), &RenderDoc::default(), b, text, sw, bw)
                    .unwrap();
            let info = hc_stage::text::layout_info(&layout, b.fs() * sw / 100.0).unwrap();
            assert!(info.width <= sw * 0.945, "宽不溢出: {}", info.width);
            assert!(
                info.height <= sw * (720.0 / 1280.0) * 0.77,
                "高不溢出: {}",
                info.height
            );
            assert!(
                info.height > sw * (720.0 / 1280.0) * 0.25,
                "应铺满（不是缩成一小块）: {}",
                info.height
            );
        }
        // 渲染：黑底上有白色文字像素
        let bmp = r.render_bitmap(&doc_s, 640, 360).unwrap();
        let px = bmp
            .data
            .chunks_exact(4)
            .filter(|p| p[0] > 180 && p[1] > 180 && p[2] > 180)
            .count();
        assert!(px > 500, "应有大量白色文字像素: {px}");
        // 黑底占比高
        let dark = bmp
            .data
            .chunks_exact(4)
            .filter(|p| p[0] < 30 && p[1] < 30 && p[2] < 30)
            .count();
        let total_px = bmp.data.len() / 4;
        assert!(dark * 4 > total_px * 3, "应大部分是黑底: {dark}/{total_px}");
        // 带下一段 + 页码的文档也能出图（非空白页）
        let with_next = PrompterView {
            next: "下一句话".into(),
            ..view_short.clone()
        };
        let doc_n = build_doc(&with_next, &r, 1280.0, 720.0);
        assert_eq!(doc_n.blocks.len(), 3, "主文字 + 下一段 + 页码");
        assert!(r.render_bitmap(&doc_n, 640, 360).is_ok());
    }
}
