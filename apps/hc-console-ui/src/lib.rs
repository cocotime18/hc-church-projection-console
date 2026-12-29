//! HC投影控制台 v1.1 控制台界面宿主（Tauri 2，W2/W3）：
//! - Tauri 宿主：WebView2 加载 console-web/dist（内嵌资源），窗口标题「HC投影控制台 · v1.1」；
//! - `core_cmd` 命令：前端 invoke → 桥线程转发 core → 原样回 `{ok,result,error}`；
//! - `core://push` 事件：桥线程把 core 的 state / sessions / templates / snapshot / toast / recovered / connected 推给前端；
//! - `hcimg` 自定义协议（W3）：`/thumb|preview|overlay/<item>/<page>` → hc-stage 离屏渲染的 PNG（[`preview`]）；
//! - `preview_meta` 命令：这一页是图还是视频、视频绝对路径（前端 `<video>` 播，asset 协议按需放行该文件）；
//! - 心跳线程：每 200ms `watch::beat()`（Tauri 事件循环不 beat，否则 supervisor 3s 判卡死重启）。
#![allow(unsafe_code)] // 仅 ppt.rs 全局热键线程（RegisterHotKey / GetMessageW / PostThreadMessageW）2 处，见 docs/03 §0 unsafe 白名单

mod bridge;
mod micwatch;
mod ppt;
mod prefs;
mod preview;
mod prompter;
mod protocol;
mod records;
mod songocr;
mod update;

use preview::PreviewService;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::http::StatusCode;
use tauri::{Emitter, Manager, State};

pub struct AppState {
    bridge: bridge::Bridge,
    preview: PreviewService,
}

/// 2026-12-28：素材库封面可能是历史绝对路径（例如软件搬到 dist 后 materials.json 里仍是旧 data/thumbs/*.jpg）。
/// Tauri asset 协议默认只放行当前 dataRoot；前端加载素材库时把封面所在目录动态加入白名单，避免 594 张图全部 403 空白。
#[tauri::command]
fn asset_allow_dir(app: tauri::AppHandle, dir: String) -> Result<bool, String> {
    let p = Path::new(&dir);
    if !p.is_dir() {
        return Ok(false);
    }
    app.asset_protocol_scope()
        .allow_directory(p, true)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// 主窗 normal 矩形（外框左上 + 内区大小，物理像素）。
#[derive(Clone, Copy)]
struct WinRect {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    maximized: bool,
}

/// 主窗 normal 矩形记忆：窗口移动/缩放事件只改内存 + 置脏，守护线程 500ms 内落盘一次。
static WIN_MEM: Mutex<Option<WinRect>> = Mutex::new(None);
static WIN_DIRTY: AtomicBool = AtomicBool::new(false);
/// 关窗保护：用户确认「保存并关闭 / 不保存」后置 true，二次 CloseRequested 直接放行。
static FORCE_CLOSE: AtomicBool = AtomicBool::new(false);

/// 记一次窗口矩形：`maximized=true` 只在已有 normal 矩形上翻标志（最大化时的 outer 尺寸不能用）。
fn record_bounds(x: i32, y: i32, w: u32, h: u32, maximized: bool) {
    if let Ok(mut g) = WIN_MEM.lock() {
        if maximized {
            if let Some(m) = g.as_mut() {
                m.maximized = true;
            }
        } else {
            *g = Some(WinRect {
                x,
                y,
                w,
                h,
                maximized: false,
            });
        }
    }
    WIN_DIRTY.store(true, Ordering::SeqCst);
}

/// 窗口事件 → 记 normal 矩形（最大化/最小化时的虚拟坐标不记；同 6.3 getNormalBounds 口径）。
fn note_win_change(w: &tauri::Window) {
    if w.is_maximized().unwrap_or(false) {
        record_bounds(0, 0, 0, 0, true);
        return;
    }
    if w.is_minimized().unwrap_or(false) {
        return;
    }
    if let (Ok(p), Ok(s)) = (w.outer_position(), w.inner_size()) {
        if s.width < 400 || s.height < 300 || p.x < -10000 || p.y < -10000 {
            return;
        }
        record_bounds(p.x, p.y, s.width, s.height, false);
    }
}

fn flush_win() {
    let mem = WIN_MEM.lock().ok().and_then(|g| *g);
    if let Some(m) = mem {
        if let Err(e) = prefs::set_win(m.x, m.y, m.w, m.h, m.maximized) {
            hc_base::warn!("窗口偏好写盘失败：{e}");
        }
    }
}

/// LAN 角色令牌（W8b-2，6.3 `HCConsole.lan.tokens()`）：读 `data/lan-token.json` 的 `roles` 表。
/// 提词器小窗/独立浮窗的 iframe 要带 `&token=<prompter>`（LAN `/api/*` 有令牌文件时不给匿名 401）。
#[tauri::command]
fn lan_tokens() -> Value {
    hc_base::paths::Paths::discover()
        .ok()
        .and_then(|p| std::fs::read(p.data_root.join("lan-token.json")).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.get("roles").cloned())
        .unwrap_or_else(|| json!({}))
}

/// 界面偏好（W8a）：读/合并写 `data/ui-prefs.json`（win / sideW / skin …）。
#[tauri::command]
fn ui_prefs_get() -> Value {
    prefs::load()
}

#[tauri::command]
fn ui_prefs_set(patch: Value) -> Result<Value, String> {
    prefs::patch(&patch)
}

/// 读本地资源存放路径（`hc.paths.json` → `legacyMediaRoot`，旧版默认 `D:/date`）。
#[tauri::command]
fn local_root_get() -> Result<Value, String> {
    let p = hc_base::paths::Paths::discover().map_err(|e| e.to_string())?;
    let path = p.legacy_media_root.to_string_lossy().replace('\\', "/");
    Ok(json!({ "ok": true, "path": path }))
}

/// P1-7：背景抽屉自定义目录书签——列出目录下可作背景的图片/视频（不移动/不改任何文件），
/// 同时把该目录放行给 asset 协议，前端用 convertFileSrc 直接预览。<br/>返回 `{ok, dir, items:[{name,path,kind}]}`。
#[tauri::command]
fn bg_dir_list(app: tauri::AppHandle, path: String) -> Result<Value, String> {
    let dir = Path::new(&path);
    if !dir.is_dir() {
        return Err(format!("文件夹不存在：{path}"));
    }
    let _ = app.asset_protocol_scope().allow_directory(dir, true);
    let mut items: Vec<Value> = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| format!("读取文件夹失败：{e}"))?;
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if name.starts_with('.') {
            continue;
        }
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let kind = match ext.as_str() {
            "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif" | "avif" => "image",
            "mp4" | "webm" | "mov" | "m4v" | "mkv" | "avi" => "video",
            _ => continue,
        };
        items.push(json!({
            "name": name,
            "path": p.to_string_lossy().replace('\\', "/"),
            "kind": kind,
        }));
        if items.len() >= 600 {
            break;
        }
    }
    items.sort_by(|a, b| {
        let an = a.get("name").and_then(Value::as_str).unwrap_or("");
        let bn = b.get("name").and_then(Value::as_str).unwrap_or("");
        an.to_lowercase().cmp(&bn.to_lowercase())
    });
    Ok(json!({"ok": true, "dir": path, "items": items}))
}

/// 2026-12-28：场次封面图库（内置）——扫描 `content/library/covers/<分类>/*.jpg|png|webp`
/// （分类目录名可带 `01_` 序号前缀，返回时去掉），返回 `{ok, dir, items:[{cat, name, path}]}`；
/// 同时把图库目录放行给 asset 协议，前端用 convertFileSrc 直接显示缩略图。
#[tauri::command]
fn cover_library_list(app: tauri::AppHandle) -> Result<Value, String> {
    let p = hc_base::paths::Paths::discover().map_err(|e| e.to_string())?;
    let root = p.fonts_root.join("library").join("covers");
    let _ = app.asset_protocol_scope().allow_directory(&root, true);
    scan_cover_library(&root)
}

/// 封面图库目录扫描（纯函数，便于单测）：分类目录名去掉 `01_` / `1-` 这类序号前缀。
fn scan_cover_library(root: &Path) -> Result<Value, String> {
    fn clean_cat(raw: &str) -> String {
        let s = raw.trim();
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i > 0 && i < b.len() && (b[i] == b'_' || b[i] == b'-') {
            return s[i + 1..].to_string();
        }
        s.to_string()
    }
    fn push_dir(dir: &Path, cat: &str, items: &mut Vec<Value>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for p in files {
            let ext = p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
                continue;
            }
            let name = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if name.starts_with('.') {
                continue;
            }
            items.push(json!({
                "cat": cat,
                "name": name,
                "path": p.to_string_lossy().replace('\\', "/"),
            }));
            if items.len() >= 600 {
                return;
            }
        }
    }
    let mut items: Vec<Value> = Vec::new();
    if root.is_dir() {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
            .map_err(|e| format!("读取封面图库失败：{e}"))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        if dirs.is_empty() {
            push_dir(root, "", &mut items);
        } else {
            for d in dirs {
                let raw = d
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let cat = clean_cat(&raw);
                push_dir(&d, &cat, &mut items);
            }
        }
    }
    Ok(json!({"ok": true, "dir": root.to_string_lossy().replace('\\', "/"), "items": items}))
}

#[cfg(test)]
mod cover_library_tests {
    use super::*;

    fn tmp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hc-cover-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scan_covers_splits_categories_and_strips_order_prefix() {
        let root = tmp_root("cat");
        let a = root.join("01_幸福");
        let b = root.join("02_基督教风格");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("幸福_02_山顶.jpg"), b"x").unwrap();
        std::fs::write(a.join("幸福_01_金色.JPG"), b"y").unwrap();
        std::fs::write(a.join("说明.txt"), b"skip").unwrap();
        std::fs::write(b.join("01_哥特教堂.png"), b"z").unwrap();
        let v = scan_cover_library(&root).unwrap();
        let items = v["items"].as_array().unwrap();
        assert_eq!(items.len(), 3, "只收图片、不收 txt: {items:?}");
        let cats: Vec<&str> = items.iter().map(|x| x["cat"].as_str().unwrap()).collect();
        assert_eq!(cats, vec!["幸福", "幸福", "基督教风格"]);
        let names: Vec<&str> = items.iter().map(|x| x["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["幸福_01_金色", "幸福_02_山顶", "01_哥特教堂"]);
        assert!(items[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("01_幸福/幸福_01_金色.JPG"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_covers_flat_dir_has_empty_category_and_missing_dir_is_empty() {
        let root = tmp_root("flat");
        std::fs::write(root.join("a.jpg"), b"x").unwrap();
        let v = scan_cover_library(&root).unwrap();
        let items = v["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["cat"], "");
        let _ = std::fs::remove_dir_all(&root);
        let missing = root.join("not-exist");
        let v2 = scan_cover_library(&missing).unwrap();
        assert_eq!(v2["items"].as_array().unwrap().len(), 0);
    }
}

/// P1-8：窗口拖放导入——WebView2 HTML5 drop 拿不到真实路径时，前端把 File 字节传进来落临时文件，
/// 再交给 core 的 session.importPC / importPect 走同一导入链路（不修改原文件）。
#[tauri::command]
fn write_temp_import(data: Vec<u8>, name: String) -> Result<Value, String> {
    if data.is_empty() {
        return Err("拖入的文件是空的".into());
    }
    if data.len() > 512 * 1024 * 1024 {
        return Err("文件超过 512MB，请用「转移 → 导入」选择文件".into());
    }
    let base = std::env::temp_dir().join("hc-console-import-drop");
    std::fs::create_dir_all(&base).map_err(|e| format!("建临时目录失败：{e}"))?;
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') || !c.is_ascii() {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = if clean.trim().is_empty() {
        "drop.bin".to_string()
    } else {
        clean
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dest = base.join(format!("{}-{stamp}-{}", std::process::id(), clean));
    std::fs::write(&dest, &data).map_err(|e| format!("写临时文件失败：{e}"))?;
    Ok(json!({"ok": true, "path": dest.to_string_lossy().replace('\\', "/"), "bytes": data.len()}))
}

/// 设置本地资源存放路径（对应兼容投影软件的「本地资源存放路径」设置）：
/// 写 `hc.paths.json` 的 `legacyMediaRoot` 并立即放行新目录的 asset 协议；不移动/删除任何素材文件。
/// 已有节目里 `D:/date/...` 的旧路径映射由各服务启动时读取配置，重启软件后全量生效。
#[tauri::command]
fn local_root_set(app: tauri::AppHandle, path: String) -> Result<Value, String> {
    let p = hc_base::paths::Paths::discover().map_err(|e| e.to_string())?;
    let (old, new_path) =
        hc_base::paths::set_legacy_media_root(&p.root, &path).map_err(|e| e.to_string())?;
    let new_dir = std::path::PathBuf::from(&new_path);
    let _ = app.asset_protocol_scope().allow_directory(&new_dir, true);
    Ok(json!({
        "ok": true,
        "path": new_path,
        "oldPath": old,
        "configFile": p.root.join(hc_base::paths::CONFIG_FILE).to_string_lossy()
    }))
}

/// 窗口动作（W8a，施工图 §6 命令表 `shell_window`）：`minimize | maximize | close`。
/// 关主窗 → `run()` 返回 → `main()` 里 `request_supervisor_quit()`（同 7.0）。
#[tauri::command]
fn shell_window(app: tauri::AppHandle, action: String) -> Result<(), String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "找不到主窗口".to_string())?;
    match action.as_str() {
        "minimize" => win.minimize().map_err(|e| e.to_string()),
        "maximize" => {
            if win.is_maximized().unwrap_or(false) {
                win.unmaximize().map_err(|e| e.to_string())
            } else {
                win.maximize().map_err(|e| e.to_string())
            }
        }
        "close" => {
            win.close().map_err(|e| e.to_string())?;
            Ok(())
        }
        _ => Err(format!("不支持的窗口动作：{action}")),
    }
}

/// 前端 invoke('core_cmd', { cmd, args }) → core 响应原样封成 `{ok,result,error}`。
#[tauri::command]
async fn core_cmd(
    state: State<'_, AppState>,
    cmd: String,
    args: Option<Value>,
) -> Result<Value, String> {
    let bridge = state.bridge.clone();
    let args = args.unwrap_or_else(|| json!({}));
    match bridge.request(&cmd, args).await {
        Ok(result) => Ok(json!({ "ok": true, "result": result, "error": Value::Null })),
        Err(message) => Ok(json!({
            "ok": false,
            "result": Value::Null,
            "error": { "code": "E_IPC", "message": message }
        })),
    }
}

/// 页预览元信息（W3）：`{kind:"image"|"video", slot, videoSrc, hash, item, page}`。
/// 视频页顺带把该视频文件加进 asset 协议白名单（前端用 `convertFileSrc(videoSrc)` 交给 `<video>` 播）。
#[tauri::command]
async fn preview_meta(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    item: usize,
    page: usize,
) -> Result<Value, String> {
    let preview = state.preview.clone();
    let meta = preview.meta(item, page).await?;
    if let Some(src) = meta.get("videoSrc").and_then(Value::as_str) {
        if !src.is_empty() {
            let _ = app.asset_protocol_scope().allow_file(Path::new(src));
        }
    }
    Ok(meta)
}

/// PPT 放映（W7b）：显示器列表 / 开始放映 / 放映控制（宿主见 [`ppt`]）。
#[tauri::command]
async fn ppt_displays() -> Result<Value, String> {
    Ok(ppt::displays())
}

#[tauri::command]
async fn ppt_start(
    window: tauri::WebviewWindow,
    path: String,
    display_index: Option<usize>,
) -> Result<Value, String> {
    let r = ppt::start(&path, display_index).await;
    // W9g：同 6.3 ppt-block「WPS 启动放映时可能把自己带到前台；把控制台拉回来」（win.moveTop()+focus()）
    if r.is_ok() {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    r
}

#[tauri::command]
async fn ppt_cmd(cmd: String) -> Result<Value, String> {
    ppt::cmd(&cmd).await
}

/// 提词器第二屏（W8b）：`prompter_screen_status` → `{open,single,monitor,display}`；`prompter_screen_toggle` 开/关（见 [`prompter`]）。
#[tauri::command]
fn prompter_screen_status() -> Value {
    prompter::status()
}

#[tauri::command]
fn prompter_screen_toggle(app: tauri::AppHandle) -> Result<Value, String> {
    prompter::toggle(&app)
}

/// 把前端「＋图片 / Ctrl+V 粘贴图片」的字节存到 `<assets_root>/pasted/img_<ms>_<salt>.<ext>`，返回绝对路径（正斜杠）。
/// 写完前端把该路径当块 `src`（hc-stage 绝对路径直读；页面显示走 asset 协议 convertFileSrc，根目录已放行）。
#[tauri::command]
fn save_pasted_image(data: Vec<u8>, ext: String) -> Result<String, String> {
    if data.is_empty() {
        return Err("图片是空的".into());
    }
    let paths = hc_base::paths::Paths::discover().map_err(|e| e.to_string())?;
    let dir = paths.assets_root.join("pasted");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let e = match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "jfif" | "jpe" => "jpg",
        "gif" => "gif",
        "webp" => "webp",
        "bmp" => "bmp",
        _ => "png",
    };
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let salt = std::process::id() % 1000;
    let path = dir.join(format!("img_{ms}_{salt}.{e}"));
    std::fs::write(&path, &data).map_err(|e| format!("写图片失败: {e}"))?;
    Ok(path.to_string_lossy().replace('\\', "/"))
}

/// 从原生对话框选中的本地图片路径拷贝到 `<assets_root>/pasted/`（块存绝对路径，源图移动/删除后仍在）。
#[tauri::command]
fn copy_image_to_pasted(path: String) -> Result<String, String> {
    let pb = std::path::PathBuf::from(&path);
    if !pb.is_file() {
        return Err("文件不存在".into());
    }
    let raw_ext = pb
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let e = match raw_ext.as_str() {
        "jpg" | "jpeg" | "jfif" | "jpe" => "jpg",
        "gif" => "gif",
        "webp" => "webp",
        "bmp" => "bmp",
        _ => "png",
    };
    let data = std::fs::read(&pb).map_err(|e| format!("读图片失败: {e}"))?;
    if data.is_empty() {
        return Err("图片是空的".into());
    }
    let paths = hc_base::paths::Paths::discover().map_err(|e| e.to_string())?;
    let dir = paths.assets_root.join("pasted");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let salt = std::process::id() % 1000;
    let out = dir.join(format!("img_{ms}_{salt}.{e}"));
    std::fs::write(&out, &data).map_err(|e| format!("写图片失败: {e}"))?;
    Ok(out.to_string_lossy().replace('\\', "/"))
}

/// 启动 Tauri 宿主（main 调用；返回后 main 会 `request_supervisor_quit()`）。
pub fn run(core: Option<String>, token: Option<String>) -> Result<(), String> {
    hc_base::info!("hc-console-ui v1.1 Tauri 宿主启动");
    // 心跳守护：不 beat 会被 supervisor 判卡死重启（同 7.0 hc-console-ui 主循环职责）
    let _ = std::thread::Builder::new()
        .name("hc-ui-beat".into())
        .spawn(|| loop {
            hc_base::watch::beat();
            std::thread::sleep(std::time::Duration::from_millis(200));
        });

    let preview = PreviewService::spawn();
    let preview_proto = preview.clone();

    tauri::Builder::default()
        // W7：原生文件对话框（导出保存框 / 导入打开框）——前端 @tauri-apps/plugin-dialog 的 save()/open() 走这里
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol("hcimg", move |_ctx, request, responder| {
            let svc = preview_proto.clone();
            let path = request.uri().path().to_string();
            tauri::async_runtime::spawn(async move {
                let resp = match protocol::parse_path(&path) {
                    Some((kind, item, page)) => match svc.render_png(kind, item, page).await {
                        Ok(png) => protocol::png_response(png, kind == preview::ImgKind::Thumb),
                        Err(e) => protocol::error_response(StatusCode::INTERNAL_SERVER_ERROR, e),
                    },
                    None => protocol::error_response(
                        StatusCode::BAD_REQUEST,
                        format!("hcimg 路径无效: {path}"),
                    ),
                };
                responder.respond(resp);
            });
        })
        .setup(move |app| {
            // 视频 `<video>` 走 asset 协议：工程根（data/assets/content/…）与旧媒体根先整目录放行；
            // 其余根外文件在 preview_meta 里按需 allow_file。
            if let Ok(p) = hc_base::paths::Paths::discover() {
                let scope = app.asset_protocol_scope();
                let _ = scope.allow_directory(&p.root, true);
                // T01：dataRoot（含 data/thumbs 缩略图；导入素材也可能落在 data 下）整目录放行
                if p.data_root != p.root {
                    let _ = scope.allow_directory(&p.data_root, true);
                }
                if p.legacy_media_root != p.root {
                    let _ = scope.allow_directory(&p.legacy_media_root, true);
                }
            }
            // W8a：恢复上次主窗位置/大小（只在还落在某块屏内才用；6.3 window-state.json 同口径）
            let saved = prefs::load();
            if let Some(w) = saved.get("win") {
                let g = |k: &str| w.get(k).and_then(Value::as_i64);
                if let (Some(x), Some(y), Some(ww), Some(hh)) = (g("x"), g("y"), g("w"), g("h")) {
                    if ww >= 400
                        && hh >= 300
                        && prefs::rect_visible(x as i32, y as i32, ww as i32, hh as i32)
                    {
                        if let Some(win) = app.get_webview_window("main") {
                            let _ =
                                win.set_position(tauri::PhysicalPosition::new(x as i32, y as i32));
                            let _ = win.set_size(tauri::PhysicalSize::new(ww as u32, hh as u32));
                            if w.get("maximized").and_then(Value::as_bool).unwrap_or(false) {
                                let _ = win.maximize();
                            }
                            hc_base::info!("主窗位置/大小已恢复：({x},{y}) {ww}x{hh}");
                        }
                    }
                }
            }
            // 窗口偏好落盘守护：事件只置脏，500ms 合并写一次 data/ui-prefs.json
            let _ = std::thread::Builder::new()
                .name("hc-ui-prefs".into())
                .spawn(|| loop {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if WIN_DIRTY.swap(false, Ordering::SeqCst) {
                        flush_win();
                    }
                });
            // 启动基线：窗口刚建出来时不一定有 Moved/Resized 事件 → 800ms 后把当前矩形记进 WIN_MEM 并落盘一次
            // （否则「开程序没动过窗就直接最大化/关闭」时没有 normal 矩形可记）。
            let wh = app.handle().clone();
            let _ = std::thread::Builder::new()
                .name("hc-ui-prefs-init".into())
                .spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    if let Some(win) = wh.get_webview_window("main") {
                        if win.is_maximized().unwrap_or(false) {
                            record_bounds(0, 0, 0, 0, true);
                        } else if !win.is_minimized().unwrap_or(false) {
                            if let (Ok(p), Ok(s)) = (win.outer_position(), win.inner_size()) {
                                if s.width >= 400 && s.height >= 300 && p.x > -10000 && p.y > -10000
                                {
                                    record_bounds(p.x, p.y, s.width, s.height, false);
                                }
                            }
                        }
                    }
                });
            let handle = app.handle().clone();
            let bridge = bridge::spawn(handle, core, token, preview.clone());
            app.manage(AppState { bridge, preview });
            // 全局热键 Alt+1~9（6.3 hc-win::hotkey 同口径）：按段落 no 跳段；窗口失焦也生效。
            // 是否忽略（编辑台/输入框/弹窗里不误跳）由前端判断。
            let (hk, hk_rx, hk_registered) = hc_win::hotkey::spawn_alt_digits();
            hc_base::info!("全局热键 Alt+1~9 注册成功 {hk_registered}/9");
            let hk_app = app.handle().clone();
            let _ = std::thread::Builder::new()
                .name("hc-ui-alt-hotkey".into())
                .spawn(move || {
                    let _guard = hk;
                    while let Ok(no) = hk_rx.recv() {
                        let _ = hk_app.emit(
                            "core://push",
                            json!({ "kind": "hotkey", "data": { "no": no } }),
                        );
                    }
                });
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
                    note_win_change(window)
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    // 未保存保护：core 还有未保存修改时先拦下关闭，弹窗问「保存并关闭 / 不保存 / 取消」。
                    // 以前这里直接退出，场次里刚改的内容会丢。
                    if !FORCE_CLOSE.load(Ordering::SeqCst)
                        && bridge::CORE_DIRTY.load(Ordering::SeqCst)
                    {
                        use tauri_plugin_dialog::{DialogExt, MessageDialogResult as R};
                        api.prevent_close();
                        let win = window.clone();
                        window
                            .dialog()
                            .message("当前场次有未保存的修改，关闭前要保存吗？")
                            .title("HC投影控制台 · 未保存的修改")
                            .kind(tauri_plugin_dialog::MessageDialogKind::Warning)
                            .buttons(
                                tauri_plugin_dialog::MessageDialogButtons::YesNoCancelCustom(
                                    "保存并关闭".into(),
                                    "不保存".into(),
                                    "取消".into(),
                                ),
                            )
                            .show_with_result(move |res| {
                                let save = matches!(&res, R::Yes)
                                    || matches!(&res, R::Custom(s) if s == "保存并关闭");
                                let discard = matches!(&res, R::No)
                                    || matches!(&res, R::Custom(s) if s == "不保存");
                                if save {
                                    // 保存成功后放行关闭（二次 CloseRequested 走正常退出流程）
                                    let win = win.clone();
                                    tauri::async_runtime::spawn(async move {
                                        let r = {
                                            let st = win.state::<AppState>();
                                            st.bridge.request("saveNow", json!({})).await
                                        };
                                        if let Err(e) = r {
                                            hc_base::warn!("关窗前保存失败：{e}");
                                        }
                                        FORCE_CLOSE.store(true, Ordering::SeqCst);
                                        let _ = win.close();
                                    });
                                } else if discard {
                                    FORCE_CLOSE.store(true, Ordering::SeqCst);
                                    let _ = win.close();
                                }
                            });
                        return;
                    }
                    if WIN_DIRTY.swap(false, Ordering::SeqCst) {
                        flush_win();
                    }
                    // Tauri 的 run() 在退出时走 std::process::exit，main() 里 run() 之后的
                    // request_supervisor_quit() 到不了 → 必须在这里写退出请求（HC_QUIT_REQUEST）。
                    hc_base::watch::request_supervisor_quit();
                    hc_base::info!("主窗关闭：窗口偏好已保存，已写退出请求给 supervisor");
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            core_cmd,
            asset_allow_dir,
            micwatch::micwatch_set,
            preview_meta,
            save_pasted_image,
            copy_image_to_pasted,
            ppt_displays,
            ppt_start,
            ppt_cmd,
            ui_prefs_get,
            ui_prefs_set,
            local_root_get,
            local_root_set,
            bg_dir_list,
            cover_library_list,
            write_temp_import,
            shell_window,
            prompter_screen_status,
            prompter_screen_toggle,
            lan_tokens,
            songocr::clipboard_read_image,
            songocr::clipboard_read_text,
            songocr::clipboard_write_text,
            songocr::ocr_song_image,
            songocr::ocr_song_crop,
            records::media_records_load,
            records::media_records_save,
            records::path_exists,
            records::probe_media_url,
            records::open_ext_url,
            records::open_web_player,
            update::update_state,
            update::update_check,
            update::update_download,
            update::update_stage,
            update::update_apply,
            update::update_rollback
        ])
        .run(tauri::generate_context!())
        .map_err(|e| e.to_string())
}
