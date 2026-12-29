//! 提词器第二屏（W8b）：点「第二屏」→ 起 `hc-prompter-svc.exe --data <data> --monitor <N> [--windowed]`（7.0 P7-12 同口径）。
//! 有第二块屏 → 那块屏全屏；只有一块屏 → 先 `--windowed` 窗口化（6.3 文案：接上 HDMI 第二屏后自动全屏）。
//! 再点关闭 / 提词窗自己退出（Esc）→ 状态清零并 `emit("prompter://state")` 给前端同步按钮。

use serde_json::{json, Value};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

static CHILD: Mutex<Option<Child>> = Mutex::new(None);
static GEN: AtomicU64 = AtomicU64::new(0);

fn exe_path() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let c = dir.join("hc-prompter-svc.exe");
    if c.is_file() {
        Some(c)
    } else {
        None
    }
}

fn alive() -> bool {
    let Ok(mut g) = CHILD.lock() else {
        return false;
    };
    if let Some(c) = g.as_mut() {
        if let Ok(None) = c.try_wait() {
            return true;
        }
        *g = None;
    }
    false
}

/// 目标屏：优先第一块非主屏；只有一块屏 → 主屏 + 窗口化。
fn pick_monitor() -> (usize, bool, String) {
    let ms = hc_win::monitor::list_monitors();
    if let Some(m) = ms.iter().find(|m| !m.primary && m.width > 0) {
        return (m.index, false, m.label.clone());
    }
    let p = ms.iter().find(|m| m.primary).or_else(|| ms.first());
    (
        p.map(|m| m.index).unwrap_or(0),
        true,
        p.map(|m| m.label.clone()).unwrap_or_default(),
    )
}

pub fn status() -> Value {
    let (idx, single, label) = pick_monitor();
    json!({ "open": alive(), "single": single, "monitor": idx, "display": { "label": label } })
}

fn emit_state(app: &AppHandle) {
    let _ = app.emit("prompter://state", status());
}

pub fn toggle(app: &AppHandle) -> Result<Value, String> {
    if alive() {
        GEN.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut g) = CHILD.lock() {
            if let Some(mut c) = g.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        hc_base::info!("第二屏提词：已关闭");
        emit_state(app);
        return Ok(json!({ "open": false, "single": false }));
    }
    let exe = exe_path().ok_or_else(|| {
        "找不到 hc-prompter-svc.exe（应与 hc-console-ui-svc.exe 同目录）".to_string()
    })?;
    let paths = hc_base::paths::Paths::discover().map_err(|e| e.to_string())?;
    let (idx, single, label) = pick_monitor();
    let mut cmd = Command::new(&exe);
    cmd.arg("--data")
        .arg(&paths.data_root)
        .arg("--monitor")
        .arg(idx.to_string());
    if single {
        cmd.arg("--windowed");
    }
    let child = cmd
        .spawn()
        .map_err(|e| format!("第二屏提词启动失败：{e}"))?;
    let my_gen = GEN.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut g) = CHILD.lock() {
        *g = Some(child);
    }
    hc_base::info!("第二屏提词：已启动 hc-prompter-svc（monitor={idx} single={single}）");
    // 子进程退出（提词窗 Esc / 被关）→ 清状态 + 通知前端同步按钮
    let app2 = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(600));
        if GEN.load(Ordering::SeqCst) != my_gen {
            break; // 已被 toggle 关掉或换了新实例
        }
        if !alive() {
            emit_state(&app2);
            break;
        }
    });
    emit_state(app);
    Ok(json!({ "open": true, "single": single, "monitor": idx, "display": { "label": label } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_monitor_prefers_external_and_flags_single() {
        let (idx, single, _label) = pick_monitor();
        let ms = hc_win::monitor::list_monitors();
        if ms.iter().any(|m| !m.primary) {
            assert!(!single, "有副屏时应该全屏上副屏");
            assert!(!ms[idx].primary, "选的必须是副屏");
        } else {
            assert!(single, "只有一块屏时应窗口化");
        }
        let st = status();
        assert!(st.get("open").is_some() && st.get("single").is_some());
    }
}
