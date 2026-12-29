//! 路径配置 `hc.paths.json` 与媒体路径规范化（docs/03 §1.1 `paths`）。
//!
//! 配置字段（相对路径按 hc.paths.json 所在目录解析）：
//! `dataRoot / fontsRoot / assetsRoot / legacyMediaRoot / uiWebRoot`；
//! 日志目录固定为根目录下 `logs/`。

use crate::err::{HcError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CONFIG_FILE: &str = "hc.paths.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub root: PathBuf,
    pub data_root: PathBuf,
    pub fonts_root: PathBuf,
    pub assets_root: PathBuf,
    pub legacy_media_root: PathBuf,
    pub ui_web_root: PathBuf,
    pub logs_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct RawPaths {
    #[serde(rename = "dataRoot")]
    data_root: String,
    #[serde(rename = "fontsRoot")]
    fonts_root: String,
    #[serde(rename = "assetsRoot")]
    assets_root: String,
    #[serde(rename = "legacyMediaRoot")]
    legacy_media_root: String,
    #[serde(rename = "uiWebRoot")]
    ui_web_root: String,
}

impl Default for RawPaths {
    fn default() -> Self {
        Self {
            data_root: "./data".into(),
            fonts_root: "./content".into(),
            assets_root: "./assets".into(),
            legacy_media_root: "D:/date".into(),
            ui_web_root: "./ui-web".into(),
        }
    }
}

impl Paths {
    /// 查找根目录：`HC_ROOT` 环境变量 → 当前目录 → 可执行文件目录，各自向上最多 6 层找 `hc.paths.json`。
    pub fn discover() -> Result<Paths> {
        let mut starts: Vec<PathBuf> = Vec::new();
        if let Ok(v) = std::env::var("HC_ROOT") {
            if !v.is_empty() {
                starts.push(PathBuf::from(v));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            starts.push(cwd);
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                starts.push(dir.to_path_buf());
            }
        }
        for start in starts {
            let mut cur = start;
            for _ in 0..6 {
                if cur.join(CONFIG_FILE).is_file() {
                    return Paths::load(&cur);
                }
                if !cur.pop() {
                    break;
                }
            }
        }
        Err(HcError::NotFound(format!(
            "{CONFIG_FILE}（可用 HC_ROOT 指定项目根目录）"
        )))
    }

    /// 从指定根目录读取 `hc.paths.json`。
    pub fn load(root: &Path) -> Result<Paths> {
        let cfg_path = root.join(CONFIG_FILE);
        let raw: RawPaths = if cfg_path.is_file() {
            let text =
                std::fs::read_to_string(&cfg_path).map_err(|e| HcError::io_at(&cfg_path, e))?;
            serde_json::from_str(&text).map_err(|e| HcError::json_at(&cfg_path, e))?
        } else {
            RawPaths::default()
        };
        let resolve = |p: &str| {
            let pb = PathBuf::from(p);
            if pb.is_absolute() {
                pb
            } else {
                root.join(pb)
            }
        };
        Ok(Paths {
            root: root.to_path_buf(),
            data_root: resolve(&raw.data_root),
            fonts_root: resolve(&raw.fonts_root),
            assets_root: resolve(&raw.assets_root),
            legacy_media_root: normalize_slashes(&raw.legacy_media_root),
            ui_web_root: resolve(&raw.ui_web_root),
            logs_dir: root.join("logs"),
        })
    }

    /// 旧数据里的媒体路径 → 本机可用的 PathBuf：
    /// - 斜杠统一成 `/`；
    /// - 以 `legacyMediaRoot`（旧 `D:/date`）开头的映射到本机配置的 `legacyMediaRoot`。
    pub fn normalize_media_path(&self, raw: &str) -> PathBuf {
        let norm = raw.replace('\\', "/");
        let legacy = self.legacy_media_root.to_string_lossy().replace('\\', "/");
        let legacy_trim = legacy.trim_end_matches('/');
        if let Some(rest) = strip_prefix_ci(&norm, legacy_trim) {
            let rest = rest.trim_start_matches('/');
            return if rest.is_empty() {
                self.legacy_media_root.clone()
            } else {
                self.legacy_media_root.join(rest)
            };
        }
        PathBuf::from(norm)
    }

    pub fn plan_file(&self) -> PathBuf {
        self.data_root.join("plan.json")
    }

    pub fn logs_file(&self, role: &str) -> PathBuf {
        self.logs_dir.join(format!("{role}.log"))
    }
}

fn normalize_slashes(s: &str) -> PathBuf {
    PathBuf::from(s.replace('\\', "/"))
}

/// 规范本地资源根目录：反斜杠→正斜杠、去多余结尾斜杠（Windows 盘根 `D:/` 保留）。
pub fn normalize_local_root(raw: &str) -> String {
    let s = raw.trim().replace('\\', "/");
    if s.is_empty() {
        return String::new();
    }
    let t = s.trim_end_matches('/');
    if t.is_empty() {
        return "/".into();
    }
    if t.len() == 2 && t.ends_with(':') {
        format!("{t}/")
    } else {
        t.to_string()
    }
}

/// 修改 `hc.paths.json` 的 `legacyMediaRoot`（本地资源存放路径），返回（旧值，新值）。
/// 只改配置，不移动/复制/删除任何素材文件；只有目录已存在才允许保存。
pub fn set_legacy_media_root(root: &Path, raw: &str) -> Result<(String, String)> {
    let new_path = normalize_local_root(raw);
    if new_path.is_empty() {
        return Err(HcError::Invalid("本地资源存放路径不能为空".into()));
    }
    if !Path::new(&new_path).is_dir() {
        return Err(HcError::Invalid(format!("文件夹不存在：{new_path}")));
    }
    let cfg_path = root.join(CONFIG_FILE);
    let mut v: serde_json::Value = if cfg_path.is_file() {
        let text = std::fs::read_to_string(&cfg_path).map_err(|e| HcError::io_at(&cfg_path, e))?;
        serde_json::from_str(&text).map_err(|e| HcError::json_at(&cfg_path, e))?
    } else {
        serde_json::json!({})
    };
    let Some(obj) = v.as_object_mut() else {
        return Err(HcError::Invalid(format!("{CONFIG_FILE} 不是 JSON 对象")));
    };
    let old = obj
        .get("legacyMediaRoot")
        .and_then(|x| x.as_str())
        .map(normalize_local_root)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "D:/date".into());
    obj.insert("legacyMediaRoot".into(), serde_json::json!(new_path));
    crate::fsx::write_json_atomic(&cfg_path, &v, false)?;
    Ok((old, new_path))
}

/// 大小写不敏感的 ASCII 前缀剥离（Windows 盘符路径）。
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() < prefix.len() {
        return None;
    }
    let (head, rest) = s.split_at(prefix.len());
    if head.eq_ignore_ascii_case(prefix) {
        Some(rest)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hc-base-test-{tag}-{}", crate::ids::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn set_legacy_media_root_updates_config_and_rejects_missing() {
        let root = temp_root("setlocal");
        let new_dir = root.join("media-root");
        std::fs::create_dir_all(&new_dir).unwrap();
        std::fs::write(
            root.join(CONFIG_FILE),
            r#"{"dataRoot":"./data","fontsRoot":"./content","assetsRoot":"./assets","legacyMediaRoot":"D:/date","uiWebRoot":"./ui-web"}"#,
        )
        .unwrap();
        let raw = format!("{}\\", new_dir.to_string_lossy());
        let (old, newp) = set_legacy_media_root(&root, &raw).unwrap();
        assert_eq!(old, "D:/date");
        assert_eq!(newp, new_dir.to_string_lossy().replace('\\', "/"));
        let loaded = Paths::load(&root).unwrap();
        assert_eq!(loaded.legacy_media_root, PathBuf::from(&newp));
        // 其它字段保留
        assert_eq!(loaded.data_root, root.join("./data"));
        // 不存在的目录拒绝且不改旧配置
        let bad = format!("{}/missing", newp);
        let e = set_legacy_media_root(&root, &bad).unwrap_err();
        assert!(e.to_string().contains("文件夹不存在"), "{e}");
        assert_eq!(
            Paths::load(&root).unwrap().legacy_media_root,
            PathBuf::from(&newp)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn load_relative_paths() {
        let root = temp_root("paths");
        let cfg = r#"{"dataRoot":"./data","fontsRoot":"./content","assetsRoot":"./assets","legacyMediaRoot":"D:/date","uiWebRoot":"./ui-web"}"#;
        std::fs::write(root.join(CONFIG_FILE), cfg).unwrap();
        let p = Paths::load(&root).unwrap();
        assert_eq!(p.data_root, root.join("./data"));
        assert_eq!(p.logs_dir, root.join("logs"));
        assert_eq!(p.legacy_media_root, PathBuf::from("D:/date"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn normalize_media_path_maps_legacy_root() {
        let root = temp_root("media");
        let p = Paths::load(&root).unwrap();
        let mapped = p.normalize_media_path("d:\\date\\video\\a.mp4");
        assert_eq!(mapped, PathBuf::from("D:/date/video/a.mp4"));
        let other = p.normalize_media_path("C:\\x\\b.mp3");
        assert_eq!(other, PathBuf::from("C:/x/b.mp3"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
