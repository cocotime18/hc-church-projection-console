//! 投影窗（P5 首版）：连 `hc-core-svc` → 拉 `display.snapshot` → `hc-stage::build_doc` 得 `RenderDoc`
//! → `StageRenderer::render_hwnd` 直接画到 Win32 窗口。`StageDoc/PlanChanged/Recovered/...` 事件到达即重拉重绘；
//! 断线后重读 `%TEMP%/hc-console/runtime.json` 重连（core 崩溃重启会换端口）。
//! `--offscreen <out.bmp>`：不开窗口，离屏渲一帧 640×360 BMP（集成测试用）。
#![allow(unsafe_code)] // 仅 Win32 窗口创建/消息泵一处

pub mod media;
pub mod prompter;

use hc_base::paths::Paths;
use hc_ipc::IpcClient;
use hc_stage::{build_doc, BgraBitmap, RenderDoc, StageRenderer};
use media::{page_media, MediaEngine, PageMedia};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

/// 核心地址 + token（`--core/--token` 或 runtime.json）。
pub struct Target {
    pub addr: String,
    pub token: String,
}

/// 首次连接解析：显式参数优先，否则等 `%TEMP%/hc-console/runtime.json`（最多 15s）。
pub fn resolve_target(core: Option<String>, token: Option<String>) -> Target {
    let (addr, token) = hc_base::runtime::resolve_target(core, token);
    Target { addr, token }
}

/// 快照 JSON（`display.snapshot`/`display.view` 返回 `{plan,itemIndex,pageIndex,settings,notice}`）→ `RenderDoc`。
/// 通知 `notice` 是 core 的 `NoticeState {text, until_ms}`；未过期才挂到 doc，投影窗底栏画跑马灯。
pub fn doc_from_snapshot(snap: &Value, now_ms: i64) -> Option<RenderDoc> {
    let plan: hc_model::Plan = serde_json::from_value(snap.get("plan")?.clone()).ok()?;
    let item = snap.get("itemIndex").and_then(Value::as_u64).unwrap_or(0) as usize;
    let page = snap.get("pageIndex").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mut doc = build_doc(&plan, item, page, now_ms);
    if let Some(n) = snap
        .get("notice")
        .filter(|v| v.is_object())
        .and_then(|v| serde_json::from_value::<hc_model::NoticeState>(v.clone()).ok())
    {
        if n.is_active(now_ms) {
            doc.notice = Some(n);
        }
    }
    Some(doc)
}

/// 大屏原图指纹：忽略 `now_ms`（跑马灯/倒计时的时间推进不算内容变化，避免每拍重写 prompter-shot.jpg）。
fn prompter_shot_hash(doc: &RenderDoc) -> u64 {
    let mut c = doc.clone();
    c.now_ms = 0;
    StageRenderer::doc_hash(&c)
}

/// 快照里的 `settings`（P6-5：`bgSound` 背景视频出声开关等）；缺省/解析失败 = None（按默认静音规则）。
pub fn settings_from_snapshot(snap: &Value) -> Option<hc_model::Settings> {
    snap.get("settings")
        .and_then(|v| serde_json::from_value::<hc_model::Settings>(v.clone()).ok())
}

/// 后台 IPC 线程：连 core → 首拉快照 → 事件驱动再拉 → 断线重读 runtime.json 重连。
enum Msg {
    Snap(Value),
    Display {
        action: String,
        monitor: Option<usize>,
    },
    /// W9b-2（A1）：媒体播放条 → 节目视频/音频控制（play/pause/toggle/seek/loop/volume/stop/smart）
    Video {
        action: String,
        value: Option<f64>,
    },
}

fn ipc_thread(
    tx: Sender<Msg>,
    mut ack_rx: tokio::sync::mpsc::UnboundedReceiver<Value>,
    mut vstate_rx: tokio::sync::mpsc::UnboundedReceiver<Value>,
    core: Option<String>,
    token: Option<String>,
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
            // B1：首次可用启动显式地址；断线重连必须重读 runtime.json（core 重启换端口）
            let t = if is_first {
                resolve_target(core.clone(), token.clone())
            } else {
                let (addr, token) =
                    hc_base::runtime::resolve_reconnect_target(core.clone(), token.clone());
                Target { addr, token }
            };
            if t.addr.is_empty() {
                tokio::time::sleep(Duration::from_millis(300)).await;
                continue;
            }
            let wait = if is_first {
                Duration::from_secs(10)
            } else {
                Duration::from_millis(800)
            };
            let c = match IpcClient::connect_with_retry(&t.addr, &t.token, "display", wait).await {
                Ok(c) => c,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    continue;
                }
            };
            let mut evs = c.subscribe();
            if let Ok(s) = c.call("display.view", json!({})).await {
                if tx.send(Msg::Snap(s)).is_err() {
                    return;
                }
            }
            // B4：从 core 持久化状态恢复投影开关/显示器（display 崩溃重启也能回到原屏）
            if let Ok(st) = c.call("display.status", json!({})).await {
                if st["open"].as_bool().unwrap_or(false) {
                    let _ = tx.send(Msg::Display {
                        action: "restore".into(),
                        monitor: st["monitor"].as_u64().map(|v| v as usize),
                    });
                }
            }
            let mut tick = tokio::time::interval(Duration::from_millis(400));
            let mut refresh = tokio::time::interval(Duration::from_millis(30));
            refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut pending_refresh = false;
            loop {
                tokio::select! {
                    ev = evs.recv() => match ev {
                        Ok(ev) => {
                            if ev.name == "DisplayCmd" {
                                let action = ev.payload["action"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_string();
                                let monitor = ev.payload["monitor"].as_u64().map(|v| v as usize);
                                if tx.send(Msg::Display { action, monitor }).is_err() {
                                    return;
                                }
                            }
                            if ev.name == "VideoCmd" {
                                let action = ev.payload["action"]
                                    .as_str()
                                    .unwrap_or("")
                                    .to_string();
                                let value = ev.payload["value"].as_f64();
                                if tx.send(Msg::Video { action, value }).is_err() {
                                    return;
                                }
                            }
                            if matches!(
                                ev.name.as_str(),
                                "StageDoc" | "CursorChanged" | "PlanChanged" | "Recovered"
                                    | "SettingsChanged" | "TemplatesChanged" | "NoticeChanged"
                            ) {
                                // B3：事件只做失效通知，30ms tick 内合并成一次 display.view 瘦快照
                                pending_refresh = true;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            pending_refresh = true;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    },
                    Some(ack) = ack_rx.recv() => {
                        let _ = c.call("display.ack", ack).await;
                    }
                    // W9b-2（A1）：节目媒体状态上报 core（→ VideoState 事件 → 界面媒体条）
                    Some(vs) = vstate_rx.recv() => {
                        let _ = c.call("display.videoState", vs).await;
                    }
                    _ = refresh.tick() => {
                        if !c.is_connected() {
                            break; // 断线：回外层重读 runtime.json 重连
                        }
                        if pending_refresh {
                            pending_refresh = false;
                            if let Ok(s) = c.call("display.view", json!({})).await {
                                if tx.send(Msg::Snap(s)).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    _ = tick.tick() => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
}

/// 写 24 位 BMP（源 BGRA 顶行优先）。
/// 提词器「大屏原图」生产端：把当前投影页离屏渲染成 1280×720 JPEG 写
/// `data/prompter-shot.jpg`（旧版 `capturePage` 的 Rust 等价实现），并回填
/// `prompter-state.json` 的 `shotRev/shotAtItem/shotAtPage/shotAtPageId` 让 LAN 页切到原图。
fn save_prompter_shot(renderer: &StageRenderer, doc: &RenderDoc, paths: &Paths) {
    let Ok(bmp) = renderer.render_bitmap(doc, 1280, 720) else {
        return;
    };
    if bmp.w == 0 || bmp.h == 0 || bmp.data.len() < (bmp.w * bmp.h * 4) as usize {
        return;
    }
    let img = image::RgbImage::from_fn(bmp.w, bmp.h, |x, y| {
        let i = ((y * bmp.w + x) * 4) as usize;
        image::Rgb([bmp.data[i + 2], bmp.data[i + 1], bmp.data[i]])
    });
    let data_dir = &paths.data_root;
    let _ = std::fs::create_dir_all(data_dir);
    let out = data_dir.join("prompter-shot.jpg");
    let tmp = data_dir.join(format!("prompter-shot.jpg.tmp-{}", std::process::id()));
    let Ok(file) = std::fs::File::create(&tmp) else {
        return;
    };
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(file, 72);
    if enc
        .encode_image(&image::DynamicImage::ImageRgb8(img))
        .is_err()
    {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    drop(enc);
    if std::fs::rename(&tmp, &out).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    // 回填提词状态：shotRev + 拍摄时的页标记（LAN 页用它们判断「是不是同一页」）
    let sp = data_dir.join("prompter-state.json");
    let Ok(txt) = std::fs::read_to_string(&sp) else {
        return;
    };
    let Ok(mut v) = serde_json::from_str::<Value>(&txt) else {
        return;
    };
    let Some(o) = v.as_object_mut() else {
        return;
    };
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    o.insert("shotRev".into(), json!(format!("r{ms}")));
    for (dst, src) in [
        ("shotAtItem", "currentAtItem"),
        ("shotAtPage", "currentAtPage"),
        ("shotAtPageId", "currentAtPageId"),
    ] {
        if let Some(x) = o.get(src).cloned() {
            o.insert(dst.into(), x);
        }
    }
    let tmp2 = data_dir.join(format!(
        "prompter-state.json.tmp-shot-{}",
        std::process::id()
    ));
    if std::fs::write(&tmp2, v.to_string()).is_ok() && std::fs::rename(&tmp2, &sp).is_err() {
        let _ = std::fs::remove_file(&tmp2);
    }
}

pub fn write_bmp(path: &Path, bmp: &BgraBitmap) -> Result<(), String> {
    let (w, h) = (bmp.w as usize, bmp.h as usize);
    if w == 0 || h == 0 || bmp.data.len() < w * h * 4 {
        return Err("BMP 尺寸/数据无效".into());
    }
    let row = (w * 3 + 3) & !3;
    let size = 54 + row * h;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&((row * h) as u32).to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for y in (0..h).rev() {
        let line = &bmp.data[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            out.push(line[x * 4]);
            out.push(line[x * 4 + 1]);
            out.push(line[x * 4 + 2]);
        }
        out.resize(out.len() + (row - w * 3), 0);
    }
    std::fs::write(path, &out).map_err(|e| format!("写 BMP 失败: {e}"))
}

static TOGGLE_FS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DISPLAY_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// ───────────────────────────── Win32 窗口 ─────────────────────────────

unsafe extern "system" fn wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F11};
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, PostQuitMessage, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_KEYDOWN,
        WM_PAINT,
    };
    match msg {
        WM_DISPLAYCHANGE => {
            DISPLAY_CHANGED.store(true, std::sync::atomic::Ordering::SeqCst);
            LRESULT(0)
        }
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
        WM_KEYDOWN if wp.0 == VK_F11.0 as usize => {
            TOGGLE_FS.store(true, std::sync::atomic::Ordering::SeqCst);
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => {
            TOGGLE_FS.store(true, std::sync::atomic::Ordering::SeqCst);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn create_window(
    title: &str,
    w: i32,
    h: i32,
    visible: bool,
) -> windows::core::Result<windows::Win32::Foundation::HWND> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HINSTANCE, HMODULE, HWND};
    use windows::Win32::Graphics::Gdi::HBRUSH;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, RegisterClassExW, CS_HREDRAW, CS_VREDRAW, HMENU, WINDOW_EX_STYLE,
        WNDCLASSEXW, WS_POPUP, WS_VISIBLE,
    };
    let cls: Vec<u16> = "HcDisplayWindow"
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
            if visible {
                WS_POPUP | WS_VISIBLE
            } else {
                WS_POPUP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(0)
            },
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

/// 立即结束本进程：不走 CRT/ExitProcess 的 DLL 卸载路径（实测使用 D2D/WIC 后正常 return 退出偶发卡在 ExitProcess）。
/// 立即结束本进程：不走 CRT/ExitProcess 的 DLL 卸载路径（D2D/WIC 用过后正常退出偶发卡死在 ExitProcess；见 hc-display `run` 离屏路径与 prompter 提词屏）。
pub fn hard_exit(code: i32) -> ! {
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: 伪句柄 -1 恒有效；TerminateProcess 成功则不返回。
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), code as u32);
    }
    std::process::exit(code);
}
/// B4：按当前显示器环境布局投影窗。单屏 → 1120×660 带边框窗口化 + 固定标题；多屏 → 目标屏无边框置顶全屏。
/// 返回 `(是否全屏, 实际使用的显示器下标)`；单屏窗口化 monitor 返回 None（旧版单屏不记显示器）。
fn apply_projection_layout(
    hwnd: windows::Win32::Foundation::HWND,
    requested_monitor: Option<usize>,
    saved_monitor: Option<usize>,
) -> (bool, Option<usize>) {
    use hc_win::monitor::list_monitors;
    use hc_win::window as ww;
    let h = hwnd.0 as isize;
    let monitors = list_monitors();
    if monitors.len() <= 1 {
        let m = monitors.first();
        let (ax, ay, aw, ah) = m
            .map(|m| (m.x, m.y, m.width.max(640), m.height.max(360)))
            .unwrap_or((0, 0, 1920, 1080));
        let w = 1120.min((aw - 48).max(640)).max(640);
        let hgt = 660.min((ah - 48).max(360)).max(360);
        let x = ax + (aw - w) / 2;
        let y = ay + (ah - hgt) / 2;
        ww::set_title(h, "投影输出（窗口化 · 仅检测到 1 块屏幕）");
        ww::set_framed(h, true);
        ww::set_skip_taskbar(h, true);
        ww::set_topmost(h, false);
        ww::set_click_through(h, false);
        ww::place_window(h, x, y, w, hgt);
        ww::show_activate(h);
        ww::set_layered_alpha(h, 255);
        return (false, None);
    }
    let target = requested_monitor
        .or(saved_monitor)
        .and_then(|i| monitors.get(i).cloned())
        .or_else(|| monitors.iter().find(|m| !m.primary).cloned())
        .or_else(|| monitors.first().cloned());
    let Some(m) = target else {
        return (true, None);
    };
    ww::set_title(h, "HC投影输出（全屏）");
    ww::set_framed(h, false);
    ww::set_skip_taskbar(h, true);
    ww::set_click_through(h, true);
    ww::place_window(h, m.x, m.y, m.width, m.height);
    ww::show_no_activate(h);
    ww::set_topmost(h, true);
    ww::set_click_through(h, true);
    ww::set_layered_alpha(h, 255);
    (true, Some(m.index))
}
/// 入口：`offscreen` 为 `Some` 时离屏渲一帧写 BMP 后返回；否则开 960×540 无边框窗口画到屏幕（ESC 关闭）。
pub fn run(
    core: Option<String>,
    token: Option<String>,
    offscreen: Option<PathBuf>,
) -> Result<(), String> {
    let (tx, rx) = mpsc::channel::<Msg>();
    let (ack_tx, ack_rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let (vstate_tx, vstate_rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let (c_core, c_token) = (core.clone(), token.clone());
    std::thread::spawn(move || ipc_thread(tx, ack_rx, vstate_rx, c_core, c_token));
    let mut renderer = StageRenderer::new().map_err(|e| e.to_string())?;
    if let Some(out) = offscreen {
        let snap = match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Msg::Snap(s)) => s,
            _ => return Err("等首份 display.snapshot 超时".to_string()),
        };
        let doc = doc_from_snapshot(&snap, hc_base::ids::now_ms()).ok_or("快照解析为 Plan 失败")?;
        let settings = settings_from_snapshot(&snap);
        // P5-10：若当前页是视频节目 / 背景视频，等首帧解码注入后再离屏出图（最多 3s）
        let mut engine = MediaEngine::new();
        if let Ok(paths) = Paths::discover() {
            let plan = page_media(&doc, &paths, settings.as_ref());
            engine.sync(&plan, &mut renderer);
            if plan.video.is_some() {
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline {
                    if engine.pump(&mut renderer) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
        let bmp = renderer
            .render_bitmap(&doc, 640, 360)
            .map_err(|e| e.to_string())?;
        // 写完立即硬退出（不做析构、不走 ExitProcess 卸载路径）
        match write_bmp(&out, &bmp) {
            Ok(()) => hard_exit(0),
            Err(e) => {
                eprintln!("hc-display-svc: {e}");
                hard_exit(1);
            }
        }
    }
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetClientRect, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_QUIT,
    };
    let arg_monitor = std::env::args()
        .position(|a| a == "--monitor")
        .and_then(|i| std::env::args().nth(i + 1))
        .and_then(|v| v.parse::<usize>().ok());
    let arg_fullscreen = std::env::args().any(|a| a == "--fullscreen")
        || std::env::var("HC_DISPLAY_FULLSCREEN")
            .map(|v| v == "1")
            .unwrap_or(false);
    // B4：默认隐藏待命（旧版投影窗由 F5/display.cmd 打开；core display.json 持久化恢复由 ipc_thread 发 restore）。
    // HC_DISPLAY_START_HIDDEN=0 可强制启动即可见；=1 强制隐藏。
    let start_hidden = if arg_fullscreen {
        false
    } else {
        match std::env::var("HC_DISPLAY_START_HIDDEN") {
            Ok(v) => v == "1",
            Err(_) => true,
        }
    };
    let hwnd = create_window("投影输出（窗口化 · 仅检测到 1 块屏幕）", 1120, 660, false)
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
    // 分层 alpha=255（不透明）；显示/全屏时按单屏或多屏再切点击穿透/置顶
    hc_win::window::set_layered_alpha(hwnd.0 as isize, 255);
    let auto_close = std::env::var("HC_DISPLAY_AUTOCLOSE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis);
    let started = Instant::now();
    let mut doc: Option<RenderDoc> = None;
    let mut settings: Option<hc_model::Settings> = None;
    let mut dirty = true;
    let mut quit = false;
    let mut open = !start_hidden;
    let mut requested_monitor = arg_monitor;
    let mut saved_monitor: Option<usize> = None;
    let mut layout_dirty = open;
    let mut current_monitor: Option<usize> = None;
    let mut blank = false;
    // 2026-12-29：PPT 放映期间「投影窗让位」——取消置顶压到最底、停舞台媒体与重绘，
    // 控制台编辑页面/切换场次只更新后台快照，不抢 PPT 窗口、不与其抢声音；结束时恢复原布局重绘。
    let mut ppt_hold = false;
    let mut last_size = (0u32, 0u32);
    let mut last_snap: Option<Value> = None;
    let mut last_tick = Instant::now();
    let mut last_heal = Instant::now();
    let mut current_seq: u64 = 0;
    let mut displayed_seq: u64 = 0;
    let mut acked_sig: (u64, bool, Option<usize>, u32, u32) = (0, false, None, 0, 0);
    let mut last_shot_hash: u64 = 0;
    // P5-10 媒体：按当前文档同步视频/音频播放器，每拍把最新视频帧注入渲染器
    let mut engine = MediaEngine::new();
    let media_paths = Paths::discover().ok();
    let mut doc_changed = true;
    // W9b-2（A1）：智能避让麦克风 + 节目媒体状态上报（display.videoState）
    let mut mic: Option<hc_media::MicDetector> = None;
    let mut mic_tried: Option<Instant> = None;
    let mut last_vstate_sig: Option<String> = None;
    let mut last_vstate_active = false;
    let mut last_vstate_at = Instant::now() - Duration::from_secs(1);
    // P10-2：窗口隐藏（投影关 / 最小化）时停掉视频解码与重绘，显示时再恢复（省 CPU/内存）
    let mut was_visible =
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool() };
    while !quit {
        hc_base::watch::beat();
        // B2 演练钩子（仅 debug 生效，生产 release 空函数）：模拟主循环卡死而心跳线程仍活着
        hc_base::watch::maybe_test_stall("display");
        // 1) 吸消息
        let mut msg = MSG::default();
        loop {
            let got = unsafe { PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE) };
            if !got.as_bool() {
                break;
            }
            if msg.message == WM_QUIT {
                quit = true;
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        // 2) 新快照 → 重建文档
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Snap(snap) => {
                    if let Some(seq) = snap.get("seq").and_then(Value::as_u64) {
                        current_seq = seq;
                    }
                    last_snap = Some(snap.clone());
                    settings = settings_from_snapshot(&snap);
                    if let Some(d) = doc_from_snapshot(&snap, hc_base::ids::now_ms()) {
                        doc = Some(d);
                        blank = false;
                        dirty = true;
                        doc_changed = true;
                    }
                }
                Msg::Display { action, monitor } => match action.as_str() {
                    "ppt-hold" | "ppt-standby" => {
                        // 只让位不改 open：core 仍认为投影开着、冻结状态/监控屏选择不丢；显式再次打开投影会退出让位。
                        ppt_hold = true;
                        if open {
                            hc_win::window::set_topmost(hwnd.0 as isize, false);
                            hc_win::window::lower_window(hwnd.0 as isize);
                            doc_changed = true;
                            dirty = true;
                        }
                    }
                    "fullscreen" | "full" | "open" => {
                        ppt_hold = false;
                        open = true;
                        if monitor.is_some() {
                            requested_monitor = monitor;
                        }
                        layout_dirty = true;
                    }
                    "windowed" | "restore" | "show" => {
                        ppt_hold = false;
                        open = true;
                        if monitor.is_some() {
                            requested_monitor = monitor;
                        }
                        layout_dirty = true;
                    }
                    "toggle" => {
                        ppt_hold = false;
                        open = !open;
                        if open {
                            layout_dirty = true;
                        } else {
                            hc_win::window::hide_window(hwnd.0 as isize);
                        }
                    }
                    "hide" | "close" => {
                        ppt_hold = false;
                        open = false;
                        hc_win::window::hide_window(hwnd.0 as isize);
                    }
                    "ppt-resume" => {
                        if ppt_hold {
                            ppt_hold = false;
                            doc_changed = true;
                            dirty = true;
                            if open {
                                layout_dirty = true;
                            }
                        }
                    }
                    "blank" => {
                        blank = true;
                        dirty = true;
                        doc_changed = true;
                    }
                    _ => {}
                },
                // W9b-2（A1）：媒体播放条 → 节目视频/音频控制
                Msg::Video { action, value } => match action.as_str() {
                    "play" => engine.set_paused(false),
                    "pause" => engine.set_paused(true),
                    "toggle" => engine.toggle_paused(),
                    "seek" => engine.seek_ms(value.unwrap_or(0.0).round() as i64),
                    "loop" => engine.set_loop(value.unwrap_or(0.0) != 0.0),
                    "volume" => engine.set_volume_pct(value.unwrap_or(80.0)),
                    "stop" => engine.stop_item(),
                    "smart" => engine.set_smart_duck(value.unwrap_or(0.0) != 0.0),
                    "duckvol" => engine.set_duck_vol(value.unwrap_or(10.0) as f32),
                    _ => {}
                },
            }
        }
        // 动态页（倒计时/通知跑马灯/时钟类文字）：用最新时间重建文档重绘
        // 通知跑马灯按 ~20fps 推进（肉眼顺滑）；只有倒计时时 250ms 一步就够。
        if let Some(snap) = &last_snap {
            let has_notice = doc.as_ref().map(|d| d.notice.is_some()).unwrap_or(false);
            let live = doc
                .as_ref()
                .map(|d| d.countdown_secs.is_some() || d.notice.is_some())
                .unwrap_or(false);
            let interval = if has_notice { 50 } else { 250 };
            if live && last_tick.elapsed() >= Duration::from_millis(interval) {
                last_tick = Instant::now();
                if let Some(d) = doc_from_snapshot(snap, hc_base::ids::now_ms()) {
                    doc = Some(d);
                    blank = false;
                    dirty = true;
                    doc_changed = true;
                }
            }
        }
        if TOGGLE_FS.swap(false, std::sync::atomic::Ordering::SeqCst) {
            open = !open;
            if open {
                layout_dirty = true;
            } else {
                hc_win::window::hide_window(hwnd.0 as isize);
            }
        }
        if DISPLAY_CHANGED.swap(false, std::sync::atomic::Ordering::SeqCst) && open {
            // B4：显示器增删/改分辨率 → 重选可用屏并重新布局（不保留坏坐标）
            layout_dirty = true;
            dirty = true;
        }
        // B4：打开 → 按单屏窗口化 / 多屏全屏重新布局；关闭 → 隐藏
        if layout_dirty {
            layout_dirty = false;
            if open && !ppt_hold {
                let (_fs, mon) = apply_projection_layout(hwnd, requested_monitor, saved_monitor);
                current_monitor = mon;
                if mon.is_some() {
                    saved_monitor = mon;
                }
                requested_monitor = None;
                dirty = true;
                doc_changed = true;
            } else if !open {
                hc_win::window::hide_window(hwnd.0 as isize);
                current_monitor = None;
                dirty = false;
            }
            // open && ppt_hold：保持让位，ppt-resume 会再置 layout_dirty 恢复原布局
        }
        // B4：分层 alpha 每秒自愈（旧版 Windows 会把分层窗口 alpha 打回 0）；PPT 让位期间不做
        if open && !ppt_hold && last_heal.elapsed() >= Duration::from_secs(1) {
            last_heal = Instant::now();
            if hc_win::window::tick_heal(hwnd.0 as isize, 255) {
                dirty = true;
            }
        }
        // 2.4) 可见性变化（hide/show/F5）：隐藏时停媒体，显示时重新同步并重绘
        let visible_now =
            unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool() };
        if visible_now != was_visible {
            was_visible = visible_now;
            doc_changed = true;
            dirty = true;
        }
        // 2.5) 媒体同步（文档变化时）：视频节目 / 音频节目 / 背景视频 → 起停播放器、清视频帧槽位
        if doc_changed {
            doc_changed = false;
            if let Some(paths) = media_paths.as_ref() {
                let plan = if blank || !was_visible || ppt_hold {
                    PageMedia::default()
                } else {
                    doc.as_ref()
                        .map(|d| page_media(d, paths, settings.as_ref()))
                        .unwrap_or_default()
                };
                if engine.sync(&plan, &mut renderer) {
                    dirty = true;
                }
            }
        }
        // 2.6) 每拍取最新视频帧注入槽位（有新帧 → 重绘）；窗口隐藏或 PPT 让位时不解码
        if was_visible && !ppt_hold && engine.pump(&mut renderer) {
            dirty = true;
        }
        // 2.7) W9b-2（A1）：智能音量避让的麦克风 + 节目媒体状态上报（display.videoState）
        if engine.needs_mic() {
            if mic.is_none() && mic_tried.map_or(true, |t| t.elapsed() >= Duration::from_secs(5)) {
                mic_tried = Some(Instant::now());
                mic = hc_media::MicDetector::start();
            }
        } else if mic.is_some() {
            mic = None;
        }
        engine.set_mic(mic.is_some(), mic.as_ref().is_some_and(|m| m.speaking()));
        {
            let item_src = doc
                .as_ref()
                .map(|d| {
                    d.video_src
                        .clone()
                        .or_else(|| d.audio_src.clone())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let st = engine.state_json(&item_src);
            let active = st
                .get("has_video")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut sig_v = st.clone();
            if let Some(o) = sig_v.as_object_mut() {
                o.remove("position_ms"); // 进度每拍都变：不参与「变了立刻报」的比较
            }
            let sig = sig_v.to_string();
            let due = last_vstate_at.elapsed() >= Duration::from_millis(400);
            let changed = last_vstate_sig.as_deref() != Some(sig.as_str());
            if changed || (active && due) || (!active && last_vstate_active) {
                last_vstate_sig = Some(sig);
                last_vstate_active = active;
                last_vstate_at = Instant::now();
                let _ = vstate_tx.send(st);
            }
        }
        // 3) 有变化就整帧重画
        let mut rc0 = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rc0) }.is_ok() {
            let sz = (
                (rc0.right - rc0.left).max(1) as u32,
                (rc0.bottom - rc0.top).max(1) as u32,
            );
            if sz != last_size {
                last_size = sz;
                dirty = true;
            }
        }
        if was_visible && dirty && !ppt_hold {
            let blank_doc;
            let show = if blank {
                blank_doc = RenderDoc::default();
                Some(&blank_doc)
            } else {
                doc.as_ref()
            };
            if let Some(d) = show {
                let mut rc = RECT::default();
                let ok = unsafe { GetClientRect(hwnd, &mut rc) };
                if ok.is_ok() {
                    let w = (rc.right - rc.left).max(1) as u32;
                    let h = (rc.bottom - rc.top).max(1) as u32;
                    if renderer.render_hwnd(hwnd.0 as isize, d, w, h).is_ok() {
                        dirty = false;
                        displayed_seq = current_seq;
                        // 提词器大屏原图：每换一页/文档变化生成一次 data/prompter-shot.jpg
                        let dh = prompter_shot_hash(d);
                        if dh != last_shot_hash {
                            last_shot_hash = dh;
                            if let Some(paths) = media_paths.as_ref() {
                                save_prompter_shot(&renderer, d, paths);
                            }
                        }
                    }
                }
            }
        }
        // B4：DisplayAck/DisplayStatus —— 只在已显示 seq/开关/屏/尺寸变化时回报，避免每帧 IPC
        let sig = (
            displayed_seq,
            open,
            current_monitor,
            last_size.0,
            last_size.1,
        );
        if sig != acked_sig {
            acked_sig = sig;
            let _ = ack_tx.send(json!({
                "seq": displayed_seq,
                "open": open,
                "monitor": current_monitor,
                "width": last_size.0,
                "height": last_size.1,
            }));
        }
        if let Some(ms) = auto_close {
            if started.elapsed() >= ms {
                quit = true;
            }
        }
        std::thread::sleep(Duration::from_millis(if was_visible { 16 } else { 60 }));
    }
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
    }
    hard_exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_writer_emits_valid_header_bottom_up() {
        // 2×2 BGRA：顶行红、红；底行蓝、蓝（B=255）
        let mut data = Vec::new();
        for _ in 0..4 {
            data.extend_from_slice(&[0, 0, 255, 255]); // 红（BGRA）
        }
        data[8..12].copy_from_slice(&[255, 0, 0, 255]); // 左下像素为蓝
        let bmp = BgraBitmap { w: 2, h: 2, data };
        let out = std::env::temp_dir().join(format!("hc-display-bmp-{}.bmp", std::process::id()));
        write_bmp(&out, &bmp).unwrap();
        let b = std::fs::read(&out).unwrap();
        assert_eq!(&b[0..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize,
            b.len()
        );
        // 24 位 BMP 每行 4 字节对齐：宽 2 → 6 字节补到 8 字节/行
        assert_eq!(b.len(), 54 + 8 * 2);
        assert_eq!(u32::from_le_bytes(b[10..14].try_into().unwrap()), 54);
        assert_eq!(i32::from_le_bytes(b[18..22].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(b[22..26].try_into().unwrap()), 2);
        // 自底向上存储：紧接文件头第一行是“底行”→ 蓝色像素 (B=255,G=0,R=0)
        assert_eq!(&b[54..57], &[255, 0, 0]);
        // 最后一行是“顶行”（偏移 54+8=62）→ 红色 (B=0,G=0,R=255)
        assert_eq!(&b[62..65], &[0, 0, 255]);
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn doc_from_real_fixture_plan_builds_poem_doc() {
        // 旧版真实 plan.json（19 项，索引 16 为「一件礼物」诗歌 8 段 9 页）
        let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/old-data/plan.json");
        let plan: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&p).expect("fixture plan.json")).unwrap();
        assert_eq!(plan["items"].as_array().unwrap().len(), 19);
        // 第 16 项第 0 页
        let snap = serde_json::json!({"plan": plan, "itemIndex": 16, "pageIndex": 0});
        let doc = doc_from_snapshot(&snap, 1_700_000_000_000).expect("应能构建 RenderDoc");
        assert_eq!(doc.item_index, 16);
        assert_eq!(doc.page_index, 0);
        assert_eq!(doc.page_count, 9, "诗歌 8 段 9 页（封面+8）");
        assert_eq!(doc.item_type, "poem");
        assert_eq!(doc.item_name, "一件礼物");
        // 越界光标不 panic，返回空文档
        let snap2 =
            serde_json::json!({"plan": {"name": "x", "items": []}, "itemIndex": 5, "pageIndex": 5});
        if let Some(d) = doc_from_snapshot(&snap2, 0) {
            assert_eq!(d.item_index, 5);
        }
    }

    #[test]
    fn settings_from_snapshot_reads_bg_sound_and_duck_level() {
        let snap = serde_json::json!({
            "plan": {"name": "x", "items": []},
            "itemIndex": 0,
            "pageIndex": 0,
            "settings": {"duckLevel": 55, "bgSound": {"d:/date/a.mp4": true}}
        });
        let s = settings_from_snapshot(&snap).expect("应解析出 settings");
        assert_eq!(s.duck_level, 55);
        assert_eq!(s.bg_sound.get("d:/date/a.mp4"), Some(&true));
        assert_eq!(s.scale_f32(), 1.0, "缺省字段走默认值");
        // 旧快照没有 settings → None（按默认静音规则）
        assert!(settings_from_snapshot(&serde_json::json!({"plan": {}})).is_none());
        // settings 类型不对 → None，不崩
        assert!(settings_from_snapshot(&serde_json::json!({"settings": "bad"})).is_none());
    }

    #[test]
    fn slim_display_view_builds_same_page_doc_as_full_snapshot() {
        let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/old-data/plan.json");
        let plan: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&p).expect("fixture plan.json")).unwrap();
        let idx = (16usize, 1usize); // 一件礼物 第 1 页
        let full =
            serde_json::json!({"plan": plan.clone(), "itemIndex": idx.0, "pageIndex": idx.1});
        let slim = serde_json::json!({
            "plan": {"name": plan["name"], "version": plan["version"], "items": [plan["items"][idx.0].clone()]},
            "itemIndex": 0, "pageIndex": idx.1, "slim": true, "seq": 42
        });
        let a = doc_from_snapshot(&full, 1_700_000_000_000).expect("full doc");
        let b = doc_from_snapshot(&slim, 1_700_000_000_000).expect("slim doc");
        assert_eq!(a.page_index, b.page_index);
        assert_eq!(a.page_count, b.page_count);
        assert_eq!(a.item_type, b.item_type);
        assert_eq!(a.item_name, b.item_name);
        assert_eq!(a.title, b.title);
        assert_eq!(a.lines, b.lines);
        assert_eq!(a.bg, b.bg);
        assert_eq!(a.bg_color, b.bg_color);
        assert!(
            slim.to_string().len() * 4 < full.to_string().len(),
            "瘦快照应显著小于整份 plan"
        );
    }

    #[test]
    fn doc_from_snapshot_attaches_active_notice_only() {
        let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/old-data/plan.json");
        let plan: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&p).expect("fixture plan.json")).unwrap();
        let now = 1_800_000_000_000i64;
        let snap = serde_json::json!({
            "plan": plan,
            "itemIndex": 0,
            "pageIndex": 0,
            "notice": {"text": "主日平安", "until_ms": now + 30_000}
        });
        let doc = doc_from_snapshot(&snap, now).expect("doc");
        let n = doc.notice.as_ref().expect("有效通知应挂到 RenderDoc 上");
        assert_eq!(n.text, "主日平安");
        assert!(n.is_active(now));
        // 过期（now >= until_ms）→ 不挂，投影窗不画
        let expired = doc_from_snapshot(&snap, now + 30_000).expect("doc");
        assert!(expired.notice.is_none());
        // 旧快照没有 notice 字段 / notice 为 null → None，不崩
        let snap2 = serde_json::json!({
            "plan": {"name": "x", "items": []}, "itemIndex": 0, "pageIndex": 0, "notice": null
        });
        assert!(doc_from_snapshot(&snap2, now).unwrap().notice.is_none());
    }
}
