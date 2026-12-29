//! P9-2：背景库（`backgrounds.json` 名字清单 + `backgrounds-registry.json` 登记表）。
//! 旧版登记表形如 `{version, root, items:[{id,name,file,thumb,kind,bytes,muted,…}]}`。

use hc_base::err::{HcError, Result};
use hc_base::fsx;
use hc_store::Store;
use serde_json::{json, Value};

/// `data/backgrounds.json`：旧版背景文件名清单（字符串数组）。
pub fn load_names(store: &Store) -> Result<Vec<String>> {
    store.load_backgrounds()
}

/// 写回 `data/backgrounds.json`（原子写 + 留 .bak，旧版数组形状）。
pub fn save_names(store: &Store, names: &[String]) -> Result<()> {
    fsx::write_json_atomic(
        &store.paths().data_root.join("backgrounds.json"),
        &names.to_vec(),
        true,
    )
}

/// `data/backgrounds-registry.json` 原文（`{version, root, items}`）。
pub fn load_registry(store: &Store) -> Result<Value> {
    store.load_backgrounds_registry()
}

/// 写回登记表（原子写 + 留 .bak）。
pub fn save_registry(store: &Store, reg: &Value) -> Result<()> {
    if !reg.is_object() || !reg.get("items").map(Value::is_array).unwrap_or(false) {
        return Err(HcError::Invalid("背景登记表缺少 items 数组".into()));
    }
    fsx::write_json_atomic(
        &store.paths().data_root.join("backgrounds-registry.json"),
        reg,
        true,
    )
}

/// 登记表里的背景条目；文件不存在给空表 `{version:1, root:"", items:[]}`。
pub fn registry_items(store: &Store) -> Result<Vec<Value>> {
    let reg = match load_registry(store) {
        Ok(v) => v,
        Err(_) => return Ok(Vec::new()),
    };
    Ok(reg
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// 加一条背景到登记表（按 id 或 file 去重；缺 id 自动生成 `gen_id("bg_")`；补 `at` 毫秒）。
/// 返回 `{item, items, added}`。
pub fn add_registry_item(store: &Store, mut item: Value) -> Result<Value> {
    let obj = item
        .as_object_mut()
        .ok_or_else(|| HcError::Invalid("背景条目必须是对象".into()))?;
    let file = obj
        .get("file")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if obj
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty()
    {
        obj.insert("id".into(), Value::String(hc_base::ids::gen_id("bg_")));
    }
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if obj.get("at").and_then(Value::as_i64).is_none() {
        obj.insert("at".into(), json!(hc_base::ids::now_ms()));
    }
    let mut reg = match load_registry(store) {
        Ok(v) if v.is_object() => v,
        _ => json!({"version": 1, "root": "", "items": []}),
    };
    let items = reg
        .as_object_mut()
        .and_then(|o| o.entry("items").or_insert_with(|| json!([])).as_array_mut())
        .ok_or_else(|| HcError::Invalid("背景登记表 items 不是数组".into()))?;
    let exists = items.iter().any(|x| {
        (!id.is_empty() && x.get("id").and_then(Value::as_str) == Some(id.as_str()))
            || (!file.is_empty() && x.get("file").and_then(Value::as_str) == Some(file.as_str()))
    });
    let added = !exists;
    if added {
        items.push(item.clone());
    }
    save_registry(store, &reg)?;
    Ok(json!({
        "item": item,
        "items": reg["items"],
        "added": added,
    }))
}

/// 按 id 或 file 删一条背景；返回 `{removed, items}`。
pub fn remove_registry_item(store: &Store, id_or_file: &str) -> Result<Value> {
    let mut reg = match load_registry(store) {
        Ok(v) if v.is_object() => v,
        _ => json!({"version": 1, "root": "", "items": []}),
    };
    let items = reg
        .as_object_mut()
        .and_then(|o| o.get_mut("items"))
        .and_then(Value::as_array_mut)
        .ok_or_else(|| HcError::Invalid("背景登记表 items 不是数组".into()))?;
    let before = items.len();
    items.retain(|x| {
        x.get("id").and_then(Value::as_str) != Some(id_or_file)
            && x.get("file").and_then(Value::as_str) != Some(id_or_file)
    });
    let removed = before != items.len();
    save_registry(store, &reg)?;
    Ok(json!({"removed": removed, "items": reg["items"]}))
}

/// 给文件名（不含目录）解析登记表里的完整路径（找不到返回 None）。
pub fn resolve_file(store: &Store, name: &str) -> Result<Option<String>> {
    if name.contains('/') || name.contains('\\') {
        return Ok(Some(name.to_string()));
    }
    for it in registry_items(store)? {
        if let Some(f) = it.get("file").and_then(Value::as_str) {
            if it.get("name").and_then(Value::as_str) == Some(name)
                || std::path::Path::new(f).file_name().and_then(|s| s.to_str()) == Some(name)
            {
                return Ok(Some(f.to_string()));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hc_base::paths::Paths;
    use std::path::PathBuf;

    fn temp_store(tag: &str) -> (PathBuf, Store) {
        let root = std::env::temp_dir().join(format!("hc-bg-{tag}-{}", hc_base::ids::now_ms()));
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(root.join("hc.paths.json"), r#"{"dataRoot":"./data"}"#).unwrap();
        let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/old-data");
        std::fs::copy(fx.join("backgrounds.json"), data.join("backgrounds.json")).unwrap();
        std::fs::copy(
            fx.join("backgrounds-registry.json"),
            data.join("backgrounds-registry.json"),
        )
        .unwrap();
        let paths = Paths::load(&root).unwrap();
        (root, Store::open(paths).unwrap())
    }

    #[test]
    fn backgrounds_names_and_registry_roundtrip() {
        let (root, store) = temp_store("rt");
        // 旧 backgrounds.json 名字清单可读可写回
        let names = load_names(&store).unwrap();
        assert!(names.len() >= 50, "旧背景名清单应有几十条: {}", names.len());
        let mut n2 = names.clone();
        n2.push("新背景测试.mp4".into());
        save_names(&store, &n2).unwrap();
        let back = load_names(&store).unwrap();
        assert_eq!(back, n2);
        assert_eq!(back.last().map(String::as_str), Some("新背景测试.mp4"));

        // 登记表原样读（{version,root,items}），加/去重/删
        let reg = load_registry(&store).unwrap();
        let orig_len = reg["items"].as_array().unwrap().len();
        assert!(reg.get("version").is_some() && orig_len > 0);
        let before: Value = reg.clone();
        save_registry(&store, &before).unwrap();
        assert_eq!(
            load_registry(&store).unwrap(),
            before,
            "登记表 round-trip 应一致"
        );

        let add = add_registry_item(
            &store,
            json!({"name": "测试背景.mp4", "file": "D:/bg/test.mp4", "kind": "shared", "muted": true}),
        )
        .unwrap();
        assert_eq!(add["added"], true);
        assert!(add["item"]["id"].as_str().unwrap().starts_with("bg_"));
        assert!(add["item"]["at"].as_i64().unwrap() > 0);
        let dup = add_registry_item(
            &store,
            json!({"name": "测试背景.mp4", "file": "D:/bg/test.mp4"}),
        )
        .unwrap();
        assert_eq!(dup["added"], false, "同 file 不应重复加");
        assert_eq!(dup["items"].as_array().unwrap().len(), orig_len + 1);
        assert_eq!(
            resolve_file(&store, "测试背景.mp4").unwrap().as_deref(),
            Some("D:/bg/test.mp4")
        );
        let rm = remove_registry_item(&store, "D:/bg/test.mp4").unwrap();
        assert_eq!(rm["removed"], true);
        assert_eq!(rm["items"].as_array().unwrap().len(), orig_len);
        let rm2 = remove_registry_item(&store, "D:/bg/test.mp4").unwrap();
        assert_eq!(rm2["removed"], false);
        assert!(resolve_file(&store, "不存在的背景。mp4").unwrap().is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
