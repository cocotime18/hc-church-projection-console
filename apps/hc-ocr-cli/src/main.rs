//! hc-ocr-cli（hc-ocr.exe）：按需一次性 OCR 进程，stdout 输出一层 JSON 后退出（P9-3）。
//!
//! 用法（结构照旧 `tools/ocr_words.ps1` → hc-ocr 过滤/分行/打页，输出旧加歌契约 `{title, pages:[[lines]]}`）：
//! - `hc-ocr.exe --image <歌谱图.png>`：调 Windows 自带 OCR（`tools/ocr_words.ps1`，可用 `--ps1 <路径>` / `--root <项目根>` 指定）
//! - `hc-ocr.exe --words <ocr.json>`：直接吃旧 `ocr_words.ps1` 输出（`{width,height,words:[{t,x,y,w,h}]}`，测试/离线复算用）
//! - 可选 `--out <文件>` 写文件（缺省打印 stdout）；`--version` 版本
//!
//! 一次性进程：被杀只失败这一单，不影响主程序。
#![forbid(unsafe_code)]

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

fn arg_val(args: &[String], key: &str) -> Option<String> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn find_ps1(explicit: Option<String>, root: Option<String>, image: &Path) -> Option<PathBuf> {
    if let Some(p) = explicit {
        let pb = PathBuf::from(p);
        return pb.is_file().then_some(pb);
    }
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Some(r) = root {
        cands.push(PathBuf::from(r).join("tools").join("ocr_words.ps1"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("tools").join("ocr_words.ps1"));
        cands.push(cwd.join("ocr_words.ps1"));
        // 从图片目录往上找 4 层
        let mut dir = image.parent();
        for _ in 0..4 {
            if let Some(d) = dir {
                cands.push(d.join("tools").join("ocr_words.ps1"));
                dir = d.parent();
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("tools").join("ocr_words.ps1"));
            cands.push(dir.join("..").join("tools").join("ocr_words.ps1"));
            cands.push(
                dir.join("..")
                    .join("..")
                    .join("tools")
                    .join("ocr_words.ps1"),
            );
        }
    }
    cands.into_iter().find(|p| p.is_file())
}

/// Windows `canonicalize()` 会带 `\\?\` 扩展路径前缀，WinRT 的
/// `StorageFile.GetFileFromPathAsync` 不认这种路径（报 E_INVALIDARG），要去掉。
fn strip_verbatim_prefix(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

fn run_windows_ocr(ps1: &Path, image: &Path) -> Result<String, String> {
    let img = strip_verbatim_prefix(
        image
            .canonicalize()
            .map_err(|e| format!("找不到图片 {}：{e}", image.display()))?,
    );
    let out = std::env::temp_dir().join(format!(
        "hc-ocr-{}-{}.json",
        std::process::id(),
        hc_base::ids::now_ms()
    ));
    let ps = std::env::var("SystemRoot")
        .map(|r| {
            PathBuf::from(r)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        })
        .unwrap_or_else(|_| PathBuf::from("powershell.exe"));
    let status = Command::new(ps)
        .args(["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(ps1)
        .arg("-Path")
        .arg(&img)
        .arg("-OutFile")
        .arg(&out)
        .output()
        .map_err(|e| format!("启动系统 OCR 失败：{e}"))?;
    if !status.status.success() {
        let _ = std::fs::remove_file(&out);
        let err = String::from_utf8_lossy(&status.stderr);
        return Err(format!(
            "系统 OCR 失败：{}",
            err.trim().chars().take(200).collect::<String>()
        ));
    }
    let raw = std::fs::read_to_string(&out).map_err(|e| format!("读 OCR 输出失败：{e}"))?;
    let _ = std::fs::remove_file(&out);
    Ok(raw)
}

fn finish(res: hc_ocr::OcrResult, mut out: Value) -> Value {
    if let Some(o) = out.as_object_mut() {
        o.insert("ok".into(), json!(true));
        o.insert("width".into(), json!(res.width));
        o.insert("height".into(), json!(res.height));
        o.insert("wordCount".into(), json!(res.words.len()));
    }
    out
}

fn emit(v: &Value, out_file: Option<String>) -> Result<(), String> {
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    if let Some(f) = out_file {
        std::fs::write(&f, text.as_bytes()).map_err(|e| format!("写 {f} 失败：{e}"))?;
    } else {
        println!("{text}");
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!(
            "{} {} (hc-ocr-cli)",
            hc_base::config::APP_NAME,
            hc_base::config::APP_VERSION
        );
        return Ok(());
    }
    let out_file = arg_val(&args, "--out");
    let (raw, image_hint): (String, Option<PathBuf>) = if let Some(words_file) =
        arg_val(&args, "--words")
    {
        let raw = std::fs::read_to_string(&words_file)
            .map_err(|e| format!("读词框文件 {words_file} 失败：{e}"))?;
        (raw, None)
    } else if let Some(img) = arg_val(&args, "--image") {
        let image = PathBuf::from(&img);
        let ps1 = find_ps1(
                arg_val(&args, "--ps1"),
                arg_val(&args, "--root"),
                &image,
            )
            .ok_or_else(|| {
                "找不到系统 OCR 脚本 tools/ocr_words.ps1（用 --ps1 指定，或 --words 直接喂词框 JSON）"
                    .to_string()
            })?;
        let raw = run_windows_ocr(&ps1, &image)?;
        (raw, Some(image))
    } else {
        return Err(
                "用法：hc-ocr-cli --image <歌谱图> [--root <项目根>] [--ps1 <ocr_words.ps1>] [--out <json>]；或 --words <ocr.json>"
                    .into(),
            );
    };
    let res = hc_ocr::parse_ocr_json(&raw)?;
    let width = if res.width > 0.0 { res.width } else { 1.0 };
    let mut v = hc_ocr::recognize_words(&res.words, width);
    if let Some(img) = image_hint {
        let _ = img;
    }
    v = finish(res, v);
    emit(&v, out_file)
}

fn main() {
    if let Err(e) = run() {
        let v = json!({"ok": false, "error": e});
        eprintln!("{v}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_windows_verbatim_prefix_for_winrt() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\D:\a b\歌谱.jpg")),
            PathBuf::from(r"D:\a b\歌谱.jpg")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\x.jpg")),
            PathBuf::from(r"\\server\share\x.jpg")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"D:\plain\x.jpg")),
            PathBuf::from(r"D:\plain\x.jpg")
        );
    }
}
