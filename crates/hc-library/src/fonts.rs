//! P9-2：字体索引（`content/fonts/**` + `_fonts_meta.json`）、单字体导出、`字体包.zip` 打包。
//! 旧版 `_fonts_meta.json`：数组 `{file,size,family,inner:{1:显示名,2:样式,4:PostScript,6:…}}`；
//! 对外列表形状与 `fonts.list` 一致：`[{name, family, file, size}]`（family 即 `style.font` 可用的字族键）。

use hc_base::err::{HcError, Result};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const SYSTEM_FONT: (&str, &str) = ("微软雅黑（系统）", "Microsoft YaHei");

/// P1-9：6.3 字体库「系统字体」分组（SYSTEM_FONTS）——Windows 自带/常见字体，不占字体包体积。
/// `name` 是界面显示名，`family` 是 `style.font` / CSS / 渲染端可用的字族键。
pub const SYSTEM_FONTS: &[(&str, &str)] = &[
    ("微软雅黑", "Microsoft YaHei"),
    ("宋体", "SimSun"),
    ("楷体", "KaiTi"),
    ("黑体", "SimHei"),
    ("仿宋", "FangSong"),
    ("Georgia", "Georgia"),
    ("Times New Roman", "Times New Roman"),
    ("Arial", "Arial"),
    ("Segoe UI", "Segoe UI"),
];

/// 找 `_fonts_meta.json`：支持 `fonts_root` 传 `content/fonts` 或 `content`。
pub fn find_meta(fonts_root: &Path) -> Option<PathBuf> {
    [
        fonts_root.join("builtin/_fonts_meta.json"),
        fonts_root.join("fonts/builtin/_fonts_meta.json"),
        fonts_root.join("_fonts_meta.json"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// 字体列表：`with_system=true` 时首项为系统兜底微软雅黑；其后按 `_fonts_meta.json`（缺元数据则扫目录）。
pub fn list(fonts_root: &Path, with_system: bool) -> Vec<Value> {
    let mut out = Vec::new();
    if with_system {
        for (name, family) in SYSTEM_FONTS {
            out.push(json!({
                "name": name,
                "family": family,
                "file": "",
                "size": 0,
                "system": true,
            }));
        }
    }
    if let Some(mp) = find_meta(fonts_root) {
        if let Ok(raw) = std::fs::read_to_string(&mp) {
            if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&raw) {
                for e in arr {
                    let family = e
                        .get("family")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if family.is_empty() {
                        continue;
                    }
                    let file = e
                        .get("file")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let name = e
                        .pointer("/inner/1")
                        .and_then(Value::as_str)
                        .or_else(|| e.pointer("/inner/4").and_then(Value::as_str))
                        .map(String::from)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| file.clone());
                    let size = e.get("size").and_then(Value::as_u64).unwrap_or(0);
                    out.push(json!({"name": name, "family": family, "file": file, "size": size}));
                }
                return out;
            }
        }
    }
    // 没有元数据：扫字体文件，用文件名当显示名/字族
    let mut files = Vec::new();
    walk_fonts(fonts_root, fonts_root, &mut files, 0);
    for (rel, size) in files {
        let stem = Path::new(&rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        out.push(json!({
            "name": stem,
            "family": stem,
            "file": rel,
            "size": size,
        }));
    }
    out
}

fn is_font_ext(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("ttf") | Some("otf") | Some("ttc") | Some("otc")
    )
}

fn walk_fonts(base: &Path, dir: &Path, out: &mut Vec<(String, u64)>, depth: u32) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name.starts_with('_') {
            continue;
        }
        if p.is_dir() {
            walk_fonts(base, &p, out, depth + 1);
        } else if p.is_file() && is_font_ext(&p) {
            let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            let rel = p
                .strip_prefix(base)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, size));
        }
    }
}

/// 安全解析字体相对路径：禁止 `..`/绝对路径；候选根：`root/builtin/<file>`、`root/<file>`、`root/fonts/<file>`。
pub fn resolve_font_file(fonts_root: &Path, file: &str) -> Option<PathBuf> {
    let f = file.trim().trim_start_matches('/').trim_start_matches('\\');
    if f.is_empty() || f.contains("..") || f.contains(':') {
        return None;
    }
    [
        fonts_root.join("builtin").join(f),
        fonts_root.join("fonts").join("builtin").join(f),
        fonts_root.join(f),
        fonts_root.join("fonts").join(f),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// 单字体导出：读字体文件原始字节（给前端保存/另存用）。
pub fn export_one(fonts_root: &Path, file: &str) -> Result<Vec<u8>> {
    let p = resolve_font_file(fonts_root, file)
        .ok_or_else(|| HcError::NotFound(format!("字体文件不存在：{file}")))?;
    std::fs::read(&p).map_err(|e| HcError::io_at(&p, e))
}

/// 字体包 zip：把 `fonts_root` 下（含 `_fonts_meta.json`）全部字体文件打成 `fonts/<相对路径>`（Store 模式，不压缩）。
pub fn pack_zip(fonts_root: &Path) -> Result<Vec<u8>> {
    // 兼容 fonts_root 传 content/fonts（builtin 直接在下）或 content（字体在 fonts/builtin 下）
    let base = if fonts_root.join("builtin").is_dir() {
        fonts_root.to_path_buf()
    } else if fonts_root.join("fonts").is_dir() {
        fonts_root.join("fonts")
    } else {
        fonts_root.to_path_buf()
    };
    let base = base.as_path();
    let mut files: Vec<(String, u64)> = Vec::new();
    walk_fonts(base, base, &mut files, 0);
    if let Some(mp) = find_meta(fonts_root) {
        if let Ok(rel) = mp.strip_prefix(base) {
            let size = std::fs::metadata(&mp).map(|m| m.len()).unwrap_or(0);
            files.push((rel.to_string_lossy().replace('\\', "/"), size));
        }
    }
    if files.is_empty() {
        return Err(HcError::NotFound(format!(
            "字体目录里没有字体文件：{}",
            fonts_root.display()
        )));
    }
    files.sort();
    let mut cur = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut cur);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (rel, _) in &files {
            let p = base.join(rel);
            let Ok(bytes) = std::fs::read(&p) else {
                continue;
            };
            zw.start_file(format!("fonts/{rel}"), opts)
                .map_err(|e| HcError::Invalid(format!("zip 写入失败：{e}")))?;
            zw.write_all(&bytes)
                .map_err(|e| HcError::Invalid(format!("zip 写入失败：{e}")))?;
        }
        zw.finish()
            .map_err(|e| HcError::Invalid(format!("zip 收尾失败：{e}")))?;
    }
    Ok(cur.into_inner())
}

/// 按字体文件（相对路径或文件名）查它对外暴露的 family（`style.font` 用）。
pub fn family_of(fonts_root: &Path, file: &str) -> Option<String> {
    list(fonts_root, false)
        .into_iter()
        .find(|f| f.get("file").and_then(Value::as_str) == Some(file))
        .and_then(|f| f.get("family").and_then(Value::as_str).map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_fonts(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("hc-fonts-{tag}-{}", hc_base::ids::now_ms()));
        let b = root.join("fonts").join("builtin");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(b.join("Alpha.ttf"), b"AAAA-font-bytes").unwrap();
        std::fs::write(b.join("Beta.otf"), b"BBBBBB").unwrap();
        std::fs::write(b.join("readme.txt"), b"not font").unwrap();
        std::fs::write(
            b.join("_fonts_meta.json"),
            r#"[{"file":"Alpha.ttf","size":15,"family":"alpha","inner":{"1":"阿尔法体"}},{"file":"Beta.otf","size":6,"family":"beta","inner":{"4":"Beta Postscript"}}]"#,
        )
        .unwrap();
        root
    }

    #[test]
    fn font_list_export_and_zip_pack() {
        let root = temp_fonts("list");
        let flist = self::list(&root, true);
        // P1-9：系统字体 9 款（微软雅黑/宋体/楷体/黑体/仿宋/Georgia/Times New Roman/Arial/Segoe UI）+ 2 个内置
        assert_eq!(flist.len(), 9 + 2, "9 个系统字体 + 2 个内置: {flist:?}");
        for (i, item) in flist.iter().take(9).enumerate() {
            assert_eq!(item["system"], true, "第 {i} 项应为系统字体: {item:?}");
            assert_eq!(item["size"], 0);
            assert_eq!(item["file"], "");
        }
        assert_eq!(flist[0]["name"], "微软雅黑");
        assert_eq!(flist[0]["family"], "Microsoft YaHei");
        assert_eq!(flist[1]["family"], "SimSun");
        assert_eq!(flist[2]["family"], "KaiTi");
        assert_eq!(flist[3]["family"], "SimHei");
        assert_eq!(flist[4]["family"], "FangSong");
        assert!(flist[5..9].iter().any(|f| f["family"] == "Georgia"));
        assert!(flist[5..9].iter().any(|f| f["family"] == "Times New Roman"));
        assert_eq!(flist[9]["name"], "阿尔法体");
        assert_eq!(flist[9]["family"], "alpha");
        assert_eq!(flist[10]["name"], "Beta Postscript");
        assert!(
            flist[9].get("system").is_none(),
            "内置字体不应带 system 标记"
        );
        // 免系统字体（with_system=false）时只剩 2 个内置（避免老调用方被系统项干扰）
        let nosys = self::list(&root, false);
        assert_eq!(nosys.len(), 2, "{nosys:?}");
        assert_eq!(nosys[0]["name"], "阿尔法体");
        assert_eq!(family_of(&root, "Beta.otf").as_deref(), Some("beta"));
        // 无系统兜底、无元数据时扫描字体文件（忽略 txt/下划线）
        let bare = std::env::temp_dir().join(format!("hc-fonts-bare-{}", hc_base::ids::now_ms()));
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::write(bare.join("Gamma.ttc"), b"G").unwrap();
        std::fs::write(bare.join("_fonts_meta.json.tmp"), b"x").unwrap();
        let l = list(&bare, false);
        assert_eq!(l.len(), 1, "{l:?}");
        assert_eq!(l[0]["name"], "Gamma");
        // 单字体导出 + 路径穿越防护
        assert_eq!(export_one(&root, "Alpha.ttf").unwrap(), b"AAAA-font-bytes");
        assert!(export_one(&root, "../outside.ttf").is_err());
        assert!(export_one(&root, "nope.ttf").is_err());
        // 字体包 zip：可被标准 zip 解出相同字节
        let bytes = pack_zip(&root).unwrap();
        let mut ar = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut names: Vec<String> = (0..ar.len())
            .map(|i| ar.by_index(i).unwrap().name().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                "fonts/builtin/Alpha.ttf",
                "fonts/builtin/Beta.otf",
                "fonts/builtin/_fonts_meta.json"
            ],
            "{names:?}"
        );
        let mut got = Vec::new();
        std::io::Read::read_to_end(
            &mut ar.by_name("fonts/builtin/Alpha.ttf").unwrap(),
            &mut got,
        )
        .unwrap();
        assert_eq!(got, b"AAAA-font-bytes");
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(bare);
    }
}
