//! 原子写 JSON / 备份（docs/02 §10、docs/03 §1.1 `fsx`）。

use crate::err::{HcError, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text = std::fs::read_to_string(path).map_err(|e| HcError::io_at(path, e))?;
    serde_json::from_str(&text).map_err(|e| HcError::json_at(path, e))
}

/// 原子写 JSON：UTF-8 无 BOM、2 空格缩进；先写 `<文件>.tmp` 再 rename。
/// `backup=true` 时，写前把旧文件复制为 `<stem>.bak.<ext>`（`plan.json` → `plan.bak.json`）。
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T, backup: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| HcError::io_at(parent, e))?;
    }
    if backup && path.is_file() {
        let bak = backup_path(path);
        std::fs::copy(path, &bak).map_err(|e| HcError::io_at(&bak, e))?;
    }
    let mut body = serde_json::to_string_pretty(value)?;
    body.push('\n');
    let tmp = tmp_path(path);
    std::fs::write(&tmp, body.as_bytes()).map_err(|e| HcError::io_at(&tmp, e))?;
    std::fs::rename(&tmp, path).map_err(|e| HcError::io_at(path, e))?;
    Ok(())
}

pub fn backup_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let name = match path.extension().and_then(|s| s.to_str()) {
        Some(ext) => format!("{stem}.bak.{ext}"),
        None => format!("{stem}.bak"),
    };
    path.with_file_name(name)
}

pub fn tmp_path(path: &Path) -> PathBuf {
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    path.with_file_name(format!(".{name}.tmp"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hc-fsx-{tag}-{}", crate::ids::now_ms()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn atomic_write_with_backup_and_no_bom() {
        let dir = temp_dir("bak");
        let file = dir.join("plan.json");
        write_json_atomic(&file, &json!({"a": 1, "中文": "值"}), true).unwrap();
        write_json_atomic(&file, &json!({"a": 2}), true).unwrap();

        let cur: serde_json::Value = read_json(&file).unwrap();
        assert_eq!(cur["a"], 2);
        let bak: serde_json::Value = read_json(&dir.join("plan.bak.json")).unwrap();
        assert_eq!(bak["a"], 1);
        let bytes = std::fs::read(&file).unwrap();
        assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert!(!tmp_path(&file).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_path_rule() {
        assert_eq!(
            backup_path(Path::new("a/b/plan.json")),
            PathBuf::from("a/b/plan.bak.json")
        );
    }
}
