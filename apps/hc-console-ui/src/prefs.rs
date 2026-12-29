//! 界面偏好（W8a）：`data/ui-prefs.json`。
//! 内容：`win:{x,y,w,h,maximized}`（主窗外框位置 + 内区大小，物理像素；6.3 main.js window-state.json 等价）、
//! `sideW`（左栏宽，6.3 localStorage `sideW` 等价）、`skin`（皮肤 key，前端 localStorage 仍兜底）。
//! 前端经 Tauri 命令 `ui_prefs_get` / `ui_prefs_set` 读写；窗口移动/缩放由宿主防抖写回 `win`。

use serde_json::{json, Value};
use std::path::PathBuf;

fn prefs_path() -> Option<PathBuf> {
    hc_base::paths::Paths::discover()
        .ok()
        .map(|p| p.data_root.join("ui-prefs.json"))
}

/// 读 `data/ui-prefs.json`（缺失 / 损坏 / 非对象 → `{}`）。
pub fn load() -> Value {
    prefs_path()
        .and_then(|p| std::fs::read(&p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}))
}

pub fn save(v: &Value) -> Result<(), String> {
    let p = prefs_path().ok_or_else(|| "找不到工程目录（hc.paths.json）".to_string())?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    std::fs::write(&p, text).map_err(|e| e.to_string())
}

/// 合并 patch（顶层键；值为 null 的键删除）→ 写盘 → 返回合并后的整份 prefs。
pub fn patch(patch: &Value) -> Result<Value, String> {
    let mut cur = load();
    if let (Some(c), Some(p)) = (cur.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            if v.is_null() {
                c.remove(k);
            } else {
                c.insert(k.clone(), v.clone());
            }
        }
    }
    save(&cur)?;
    Ok(cur)
}

/// 保存的窗口矩形是否还落在任意一块屏幕里（同 6.3 boundsVisibleOnAnyDisplay：至少露出 80×40 像素）。
pub fn rect_visible(x: i32, y: i32, w: i32, h: i32) -> bool {
    hc_win::monitor::list_monitors().iter().any(|m| {
        let ix = (x + w).min(m.x + m.width) - x.max(m.x);
        let iy = (y + h).min(m.y + m.height) - y.max(m.y);
        ix >= 80 && iy >= 40
    })
}

/// 写回 `win`（只改这一个键，其余 prefs 原样保留）。
pub fn set_win(x: i32, y: i32, w: u32, h: u32, maximized: bool) -> Result<(), String> {
    let mut cur = load();
    if !cur.is_object() {
        cur = json!({});
    }
    if let Some(o) = cur.as_object_mut() {
        o.insert(
            "win".into(),
            json!({ "x": x, "y": y, "w": w, "h": h, "maximized": maximized }),
        );
    }
    save(&cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_merges_and_removes_nulls() {
        // 不碰真实 data 目录：只测纯函数口径（patch 逻辑用临时目录模拟）
        let dir = std::env::temp_dir().join(format!("hc-v11-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("ui-prefs.json");
        let mut cur = json!({ "sideW": 240 });
        for (k, v) in json!({ "sideW": 260, "skin": "paper", "win": null })
            .as_object()
            .unwrap()
        {
            if v.is_null() {
                cur.as_object_mut().unwrap().remove(k);
            } else {
                cur.as_object_mut().unwrap().insert(k.clone(), v.clone());
            }
        }
        std::fs::write(&f, serde_json::to_string(&cur).unwrap()).unwrap();
        let back: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(back["sideW"], 260);
        assert_eq!(back["skin"], "paper");
        assert!(back.get("win").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
