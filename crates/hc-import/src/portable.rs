//! W7c：导出便携包（zip）—— 拷到别的 Windows 电脑解压即用：
//! `HC投影控制台.exe`（supervisor 改名）+ 7 个服务 exe + `content/`（字体·模板库）+ `assets/`（背景·粘贴图 + `_portable/` 场次素材）
//! + `data/`（全部场次 + 设置/经文库等小文件；场次里的本机绝对素材路径改写成 `_portable/…` 相对路径，v1.1 按 assets 根解析）
//! + `WebView2/`（`assets/webview2/*.exe`，有就带上，没有就在报告里写 webview2:false）+ `hc.paths.json` + `使用说明.txt`。

use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

type Zw = zip::ZipWriter<BufWriter<File>>;

fn opt_for(name: &str) -> zip::write::SimpleFileOptions {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    // 文字类 + 字体（ttf/otf/ttc 能压 ~50%）走 Deflate；mp4/mp3/jpg/png 等已压缩的走 Stored
    if matches!(
        ext.as_str(),
        "json"
            | "txt"
            | "js"
            | "html"
            | "css"
            | "md"
            | "xml"
            | "svg"
            | "jsonl"
            | "ttf"
            | "otf"
            | "ttc"
            | "woff"
            | "woff2"
    ) {
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
    } else {
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)
    }
}

fn add_bytes(zw: &mut Zw, name: &str, data: &[u8]) -> Result<u64, String> {
    zw.start_file(name, opt_for(name))
        .map_err(|e| e.to_string())?;
    zw.write_all(data).map_err(|e| e.to_string())?;
    Ok(data.len() as u64)
}

fn add_file(zw: &mut Zw, src: &Path, name: &str) -> Result<u64, String> {
    let mut f = File::open(src).map_err(|e| format!("读文件失败 {}：{e}", src.display()))?;
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    zw.start_file(name, opt_for(name))
        .map_err(|e| e.to_string())?;
    std::io::copy(&mut f, zw).map_err(|e| format!("写包失败 {name}：{e}"))?;
    Ok(size)
}

/// 原样带一个目录（ui-web / tools 这类小件）。
fn add_plain_dir(
    zw: &mut Zw,
    src: &Path,
    prefix: &str,
    files: &mut usize,
    total: &mut u64,
) -> Result<(), String> {
    if !src.is_dir() {
        return Ok(());
    }
    let mut stack = vec![(src.to_path_buf(), prefix.to_string())];
    while let Some((dir, pre)) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        for ent in rd.flatten() {
            let p = ent.path();
            let name = format!("{pre}/{}", ent.file_name().to_string_lossy());
            if p.is_dir() {
                stack.push((p, name));
            } else if p.is_file() {
                *total += add_file(zw, &p, &name)?;
                *files += 1;
            }
        }
    }
    Ok(())
}

/// 解析 `ui-web/renderer/display.html`（或 display-web.html）里的 @font-face：字族 id → 字体文件名。
fn font_faces(root: &Path) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for rel in [
        ["ui-web", "renderer", "display.html"],
        ["ui-web", "renderer", "display-web.html"],
    ] {
        let p = rel.iter().fold(root.to_path_buf(), |a, b| a.join(b));
        if let Ok(txt) = std::fs::read_to_string(&p) {
            for chunk in txt.split("@font-face").skip(1) {
                let fam = chunk
                    .split("font-family:'")
                    .nth(1)
                    .and_then(|s| s.split('\'').next());
                let url = chunk
                    .split("url('")
                    .nth(1)
                    .and_then(|s| s.split('\'').next());
                if let (Some(f), Some(u)) = (fam, url) {
                    if let Some(base) = u.rsplit('/').next() {
                        m.entry(f.trim().to_string())
                            .or_insert_with(|| base.trim().to_string());
                    }
                }
            }
        }
        if !m.is_empty() {
            break;
        }
    }
    m
}

fn collect_fonts(
    v: &Value,
    faces: &BTreeMap<String, String>,
    used: &mut std::collections::BTreeSet<String>,
) {
    match v {
        Value::String(s) => {
            if let Some(f) = faces.get(s) {
                used.insert(f.clone());
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_fonts(x, faces, used)),
        Value::Object(o) => o.values().for_each(|x| collect_fonts(x, faces, used)),
        _ => {}
    }
}

/// content 只带：fonts 下"场次用到的"字体文件（filter=false 时退回全带）；不带 library（经文库/歌库 ~91MB）。
fn add_content_slim(
    zw: &mut Zw,
    content_dir: &Path,
    used_fonts: &std::collections::BTreeSet<String>,
    filter: bool,
    files: &mut usize,
    total: &mut u64,
) -> Result<(), String> {
    if !content_dir.is_dir() {
        return Ok(());
    }
    let mut stack = vec![(content_dir.to_path_buf(), "content".to_string())];
    while let Some((dir, pre)) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        for ent in rd.flatten() {
            let p = ent.path();
            let fname = ent.file_name().to_string_lossy().to_string();
            let name = format!("{pre}/{fname}");
            if p.is_dir() {
                if pre == "content" && fname.eq_ignore_ascii_case("library") {
                    // 经文库要带（content/library/bible，34MB raw → JSON Deflate 后 ~10MB）；歌库 songlib + mylib.json 不带
                    let b = p.join("bible");
                    if b.is_dir() {
                        stack.push((b, "content/library/bible".to_string()));
                    }
                    continue;
                }
                stack.push((p, name));
            } else if p.is_file() {
                let is_font = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
                    .unwrap_or(false);
                if filter && is_font && !used_fonts.contains(&fname) {
                    continue;
                }
                *total += add_file(zw, &p, &name)?;
                *files += 1;
            }
        }
    }
    Ok(())
}

/// assets 只带界面小件（logo/图标/style-packs/bg.mp4/bible-bg.jpg）；不带 pasted（粘贴图 57MB）、bg2.mp4（27MB）、webview2（另放 WebView2/）。
fn add_assets_slim(
    zw: &mut Zw,
    assets_dir: &Path,
    files: &mut usize,
    total: &mut u64,
) -> Result<(), String> {
    if !assets_dir.is_dir() {
        return Ok(());
    }
    let mut stack = vec![(assets_dir.to_path_buf(), "assets".to_string())];
    while let Some((dir, pre)) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        for ent in rd.flatten() {
            let p = ent.path();
            let fname = ent.file_name().to_string_lossy().to_string();
            let name = format!("{pre}/{fname}");
            if p.is_dir() {
                if pre == "assets"
                    && matches!(
                        fname.to_ascii_lowercase().as_str(),
                        "pasted" | "webview2" | "_portable"
                    )
                {
                    continue;
                }
                stack.push((p, name));
            } else if p.is_file() {
                if pre == "assets" && fname.eq_ignore_ascii_case("bg2.mp4") {
                    continue;
                }
                *total += add_file(zw, &p, &name)?;
                *files += 1;
            }
        }
    }
    Ok(())
}

struct MediaWalk {
    by_abs: BTreeMap<String, String>,  // norm abs → `_portable/xxx`
    by_name: BTreeMap<String, String>, // name → norm abs（重名检测）
    by_sha1: BTreeMap<String, String>, // 内容 sha1 → rel（同内容只带一份）
    pub missing: usize,
}

impl MediaWalk {
    fn rewrite(&mut self, s: &str) -> String {
        if !hc_import_abs(s) || !compat_is_media(s) {
            return s.to_string();
        }
        let norm = s.replace('\\', "/");
        if let Some(rel) = self.by_abs.get(&norm) {
            return rel.clone();
        }
        let p = PathBuf::from(&norm);
        if !p.is_file() {
            self.missing += 1;
            return s.to_string();
        }
        // 同内容去重（便携包只带一份；原路径 → 同一 rel）
        if let Ok(sha1) = crate::compat::sha1_file(&p) {
            if let Some(prev) = self.by_sha1.get(&sha1) {
                self.by_abs.insert(norm, prev.clone());
                return prev.clone();
            }
        }
        let base = norm.rsplit('/').next().unwrap_or("media").to_string();
        let mut name = base.clone();
        if let Some(prev) = self.by_name.get(&name) {
            if prev != &norm {
                let h = crate::compat::sha1_hex(norm.as_bytes());
                name = format!("{}_{base}", &h[..8]);
            }
        }
        let rel = format!("_portable/{name}");
        self.by_name.insert(name, norm.clone());
        self.by_abs.insert(norm.clone(), rel.clone());
        if let Ok(sha1) = crate::compat::sha1_file(&p) {
            self.by_sha1.insert(sha1, rel.clone());
        }
        rel
    }

    fn walk(&mut self, v: &mut Value) {
        match v {
            Value::Array(a) => {
                for x in a.iter_mut() {
                    self.walk(x);
                }
            }
            Value::Object(o) => {
                for (_, x) in o.iter_mut() {
                    self.walk(x);
                }
            }
            Value::String(s) => {
                let r = self.rewrite(s);
                if r != *s {
                    *s = r;
                }
            }
            _ => {}
        }
    }
}

fn hc_import_abs(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\'))
        || s.starts_with('/')
        || s.starts_with('\\')
}

fn compat_is_media(s: &str) -> bool {
    crate::compat::is_media_file(s)
}

/// data 根下要带走的"小文件"（设置 / 经文库 / 素材登记等；不含 sqlite / imports / media 等大件）
const DATA_JSON: &[&str] = &[
    "settings.json",
    "settings-ui.json",
    "templates.json",
    "songs.json",
    "songstyle.json",
    "bible.json",
    "backgrounds.json",
    "backgrounds-registry.json",
    "materials.json",
    "tags.json",
    "display.json",
    "online-links.json",
    "local-media.json",
    "lan.json",
    "prompter-independent.json",
];

/// 导出便携包到 `out_zip`。`root` = 工程根（含 hc.paths.json）；`current_session` = 当前场次 id（它的素材按相对路径带进包）。
pub fn export_portable(
    out_zip: &Path,
    root: &Path,
    current_session: Option<&str>,
    app_version: &str,
) -> Result<Value, String> {
    let paths = hc_base::paths::Paths::load(root).map_err(|e| format!("读取路径配置失败：{e}"))?;
    let exe_dir = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .ok_or_else(|| "无法定位程序目录".to_string())?
        .to_path_buf();
    if let Some(par) = out_zip.parent() {
        let _ = std::fs::create_dir_all(par);
    }
    let tmp = out_zip.with_extension("part");
    let file = File::create(&tmp).map_err(|e| format!("建临时包失败 {}：{e}", tmp.display()))?;
    let mut zw = zip::ZipWriter::new(BufWriter::new(file));

    let mut files = 0usize;
    let mut total = 0u64;
    let mut notes: Vec<String> = Vec::new();

    // 0) 说明 + 路径配置
    let readme = format!(
        "HC投影控制台 v{app_version} 便携包\r\n\
         ========================================\r\n\
         1. 解压到任意文件夹（路径别带特殊字符即可）；\r\n\
         2. 若这台电脑没装过 WebView2 Runtime：先运行 WebView2\\ 里的安装包（有就带上了，没有说明本包未附带）；\r\n\
         3. 双击「HC投影控制台.exe」启动（数据、字体、素材都在这一个文件夹里，不写注册表，不依赖 D 盘）；\r\n\
         4. 自带场次在首页列表里；当前场次用到的素材已放进 assets\\_portable\\（相对路径，同内容只带一份）。\r\n\
         \r\n\
         注意：本包是「只保当前场次能放」的精简包——不带 data\\imports 全量素材库、不带歌库（content\\library\\songlib）与 mylib.json，\r\n\
         带经文库（content\\library\\bible，9 个译本）、只带当前场次用到的字体（content\\fonts）与界面小图标；其它场次只有节目单、素材引用保持原路径。\r\n"
    );
    total += add_bytes(&mut zw, "使用说明.txt", readme.as_bytes())?;
    files += 1;
    let cfg = root.join("hc.paths.json");
    if cfg.is_file() {
        total += add_file(&mut zw, &cfg, "hc.paths.json")?;
        files += 1;
    }

    // 1) 8 个 exe（supervisor 改名 HC投影控制台.exe，和 package.ps1 一致）
    let exes = [
        ("hc-supervisor.exe", "HC投影控制台.exe"),
        ("hc-core-svc.exe", "hc-core-svc.exe"),
        ("hc-console-ui-svc.exe", "hc-console-ui-svc.exe"),
        ("hc-display-svc.exe", "hc-display-svc.exe"),
        ("hc-media-svc.exe", "hc-media-svc.exe"),
        ("hc-service-svc.exe", "hc-service-svc.exe"),
        ("hc-prompter-svc.exe", "hc-prompter-svc.exe"),
        ("hc-ocr-cli.exe", "hc-ocr-cli.exe"),
    ];
    for (src, dst) in exes {
        let p = exe_dir.join(src);
        if !p.is_file() {
            notes.push(format!("缺 {src}"));
            continue;
        }
        total += add_file(&mut zw, &p, dst)?;
        files += 1;
    }

    // 2) data：sessions 全部（当前场次改相对路径，其余原样）+ plan.json（改路径）+ 小 json
    //    （同时收集当前场次用到的字体 → 后面 content 只带这些字体）
    let faces = font_faces(root);
    let mut used_fonts: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut mw = MediaWalk {
        by_abs: BTreeMap::new(),
        by_name: BTreeMap::new(),
        by_sha1: BTreeMap::new(),
        missing: 0,
    };
    let cur_file = current_session.map(|c| format!("{c}.json"));
    let sessions_dir = paths.data_root.join("sessions");
    if sessions_dir.is_dir() {
        if let Ok(rd) = std::fs::read_dir(&sessions_dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if !p.is_file() {
                    continue;
                }
                let fname = ent.file_name().to_string_lossy().to_string();
                let name = format!("data/sessions/{fname}");
                let raw = std::fs::read(&p).map_err(|e| e.to_string())?;
                let is_cur = cur_file.as_deref() == Some(fname.as_str());
                if is_cur && fname.to_ascii_lowercase().ends_with(".json") {
                    if let Ok(mut v) = serde_json::from_slice::<Value>(&raw) {
                        mw.walk(&mut v);
                        collect_fonts(&v, &faces, &mut used_fonts);
                        let out = serde_json::to_vec(&v).map_err(|e| e.to_string())?;
                        total += add_bytes(&mut zw, &name, &out)?;
                        files += 1;
                        continue;
                    }
                }
                total += add_bytes(&mut zw, &name, &raw)?;
                files += 1;
            }
        }
    }
    let plan_p = paths.data_root.join("plan.json");
    if plan_p.is_file() {
        if let Ok(mut v) =
            serde_json::from_slice::<Value>(&std::fs::read(&plan_p).map_err(|e| e.to_string())?)
        {
            mw.walk(&mut v);
            collect_fonts(&v, &faces, &mut used_fonts);
            let out = serde_json::to_vec(&v).map_err(|e| e.to_string())?;
            total += add_bytes(&mut zw, "data/plan.json", &out)?;
            files += 1;
        }
    }
    for f in DATA_JSON {
        let p = paths.data_root.join(f);
        if p.is_file() {
            total += add_file(&mut zw, &p, &format!("data/{f}"))?;
            files += 1;
        }
    }

    // 4) content：只带用到的字体（Deflate）+ 不带 library；assets：只带界面小件；ui-web（投屏页 HTML，0.2MB）+ tools（0.02MB）必须带，缺了播不了
    let filter_fonts = !faces.is_empty() && !used_fonts.is_empty();
    add_content_slim(
        &mut zw,
        &paths.fonts_root,
        &used_fonts,
        filter_fonts,
        &mut files,
        &mut total,
    )?;
    add_assets_slim(&mut zw, &paths.assets_root, &mut files, &mut total)?;
    add_plain_dir(
        &mut zw,
        &paths.ui_web_root,
        "ui-web",
        &mut files,
        &mut total,
    )?;
    add_plain_dir(
        &mut zw,
        &root.join("tools"),
        "tools",
        &mut files,
        &mut total,
    )?;

    // 5) 场次引用到的素材 → assets/_portable/（同内容已映射到同一个 rel，按 rel 去重只写一次）
    let portable_media = mw.by_abs.len();
    let mut written: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (abs, rel) in &mw.by_abs {
        if !written.insert(rel.clone()) {
            continue;
        }
        let p = PathBuf::from(abs);
        let name = format!("assets/{rel}");
        match add_file(&mut zw, &p, &name) {
            Ok(n) => {
                total += n;
                files += 1;
            }
            Err(e) => notes.push(format!("素材入包失败 {abs}：{e}")),
        }
    }
    let unique_media = written.len();

    // 5) WebView2 Runtime 安装包（assets/webview2/*.exe）
    let mut webview2 = false;
    for dir in [
        paths.assets_root.join("webview2"),
        root.join("tools").join("webview2"),
    ] {
        if !dir.is_dir() {
            continue;
        }
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|x| x.to_str())
                        .map(|x| x.eq_ignore_ascii_case("exe"))
                        .unwrap_or(false)
                {
                    let fname = ent.file_name().to_string_lossy().to_string();
                    total += add_file(&mut zw, &p, &format!("WebView2/{fname}"))?;
                    files += 1;
                    webview2 = true;
                }
            }
        }
    }
    if !webview2 {
        notes.push("未带 WebView2 安装包（assets/webview2/ 为空）".into());
    }

    let mut bw = zw.finish().map_err(|e| e.to_string())?;
    bw.flush().map_err(|e| e.to_string())?;
    drop(bw);
    std::fs::rename(&tmp, out_zip).map_err(|e| format!("收尾失败：{e}"))?;

    Ok(serde_json::json!({
        "ok": true,
        "path": out_zip.to_string_lossy(),
        "bytes": total,
        "files": files,
        "portableMedia": portable_media,
        "portableMediaUnique": unique_media,
        "fonts": used_fonts.len(),
        "fontsFiltered": filter_fonts,
        "missing": mw.missing,
        "webview2": webview2,
        "notes": notes
    }))
}
