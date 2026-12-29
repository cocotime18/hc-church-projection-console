//! W9b-2（A3）：顶栏「诗歌本」右键加歌 的宿主侧两件小事 ——
//! ① `clipboard_read_image`：读剪贴板位图（`hc-win::clipboard` DIB → RGBA）→ PNG 存 `<data_root>/ocr-tmp/clip_<ms>.png`，
//!    返回 `{path, width, height}`（前端用 convertFileSrc 预览 + 送 OCR）；
//! ② `ocr_song_image {path}`：调 `hc-ocr-cli.exe --image <png> --root <工程根>`（Windows 自带 OCR，tools/ocr_words.ps1），
//!    返回 `{title, lines, pages, wordCount}`（hc-ocr::recognize_words 口径，与 6.3 歌谱 OCR 同一套分行/打页）。
//! 一次一单、失败只失败这一单（同 6.3 的 execPowerShell 一次性进程）。
#![forbid(unsafe_code)]

use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn project_root() -> Option<PathBuf> {
    hc_base::paths::Paths::discover().ok().map(|p| p.root)
}

/// hc-ocr-cli.exe：先看本 exe 同目录（打包 dist 形态），再看 `target/release`（开发形态）。
fn find_ocr_exe() -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("hc-ocr-cli.exe"));
        }
    }
    if let Some(root) = project_root() {
        cands.push(root.join("target").join("release").join("hc-ocr-cli.exe"));
    }
    cands.into_iter().find(|p| p.is_file())
}

/// 读剪贴板图片 → PNG 落盘到 `data/ocr-tmp/`；没有图片报「剪贴板里没有歌谱图片」。
/// 先读 DIB / DIBV5（位图流）；取不到再按常见注册格式名读 PNG 自定义流并解码。
#[tauri::command]
pub fn clipboard_read_image() -> Result<Value, String> {
    let (w, h, rgba) = if let Some(dib) = hc_win::clipboard::get_clipboard_rgba() {
        dib
    } else {
        let mut png_bytes: Option<Vec<u8>> = None;
        for name in ["image/png", "PNG", "image/x-png"] {
            if let Some(b) = hc_win::clipboard::read_clipboard_bytes(name) {
                png_bytes = Some(b);
                break;
            }
        }
        let bytes = png_bytes.ok_or_else(|| "剪贴板里没有歌谱图片".to_string())?;
        let img =
            image::load_from_memory(&bytes).map_err(|e| format!("剪贴板图片解析失败: {e}"))?;
        let rgba = img.to_rgba8();
        (rgba.width(), rgba.height(), rgba.into_raw())
    };
    if w == 0 || h == 0 {
        return Err("剪贴板图片是空的".into());
    }
    let img =
        image::RgbaImage::from_raw(w, h, rgba).ok_or_else(|| "剪贴板图片解析失败".to_string())?;
    let paths = hc_base::paths::Paths::discover().map_err(|e| e.to_string())?;
    let dir = paths.data_root.join("ocr-tmp");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let path = dir.join(format!("clip_{}.png", now_ms()));
    img.save(&path).map_err(|e| format!("写图片失败: {e}"))?;
    Ok(json!({
        "path": path.to_string_lossy().replace('\\', "/"),
        "width": w,
        "height": h,
    }))
}

/// 读剪贴板文字（CF_UNICODETEXT）→ 给「≡ 复制歌词加歌」用：WebView2 的 navigator.clipboard.readText
/// 在没有可信用户激活时会挂起不返回，改由宿主读快照。
#[tauri::command]
pub fn clipboard_read_text() -> Result<String, String> {
    hc_win::clipboard::get_clipboard_text().ok_or_else(|| "剪贴板里没有文字".to_string())
}

/// 写剪贴板文字（CF_UNICODETEXT）——2026-12-27 P0-3「复制整个节目单 / 复制名字」用（6.3 HCPLAN1 协议走系统剪贴板）。
#[tauri::command]
pub fn clipboard_write_text(text: String) -> Result<(), String> {
    hc_win::clipboard::set_clipboard_text(&text)
}

/// 歌谱图片 OCR：跑一次性 `hc-ocr-cli.exe --image <png> --root <工程根>` → 透传它输出的 JSON。
#[tauri::command]
pub fn ocr_song_image(path: String) -> Result<Value, String> {
    let p = path.trim();
    if p.is_empty() || !std::path::Path::new(p).is_file() {
        return Err("歌谱图片不存在".into());
    }
    run_ocr_cli(p)
}

/// W9d（A3）：手动框选一段认一段 —— 6.3 校对窗「个别行认错了，在右边框一下补认」。
/// 按原图像素框 (x, y, w, h) 裁小图落 `data/ocr-tmp/crop_*.png` → 单独 OCR → 用完删掉裁图。
#[tauri::command]
pub fn ocr_song_crop(image_path: String, x: u32, y: u32, w: u32, h: u32) -> Result<Value, String> {
    let p = image_path.trim();
    if p.is_empty() || !std::path::Path::new(p).is_file() {
        return Err("歌谱图片不存在".into());
    }
    let img = image::open(p).map_err(|e| format!("读图失败: {e}"))?;
    let (iw, ih) = (img.width(), img.height());
    if w == 0 || h == 0 || iw == 0 || ih == 0 {
        return Err("框选区域太小".into());
    }
    let x = x.min(iw - 1);
    let y = y.min(ih - 1);
    let w = w.min(iw - x).max(1);
    let h = h.min(ih - y).max(1);
    let crop = img.crop_imm(x, y, w, h);
    let dir = hc_base::paths::Paths::discover()
        .map_err(|e| e.to_string())?
        .data_root
        .join("ocr-tmp");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let out = dir.join(format!("crop_{}.png", now_ms()));
    crop.save(&out).map_err(|e| format!("写图片失败: {e}"))?;
    let r = run_ocr_cli(&out.to_string_lossy());
    let _ = std::fs::remove_file(&out);
    r
}

fn run_ocr_cli(p: &str) -> Result<Value, String> {
    let exe = find_ocr_exe()
        .ok_or_else(|| "找不到 hc-ocr-cli.exe（应与控制台同目录，或先编 release）".to_string())?;
    let root = project_root().ok_or_else(|| "找不到工程根（hc.paths.json）".to_string())?;
    let mut cmd = Command::new(&exe);
    cmd.arg("--image").arg(p).arg("--root").arg(&root);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("启动 OCR 失败: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg: String = err.trim().chars().take(200).collect();
        return Err(if msg.is_empty() {
            "OCR 识别失败".into()
        } else {
            format!("OCR 识别失败：{msg}")
        });
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str::<Value>(txt.trim()).map_err(|e| format!("OCR 输出解析失败: {e}"))
}
