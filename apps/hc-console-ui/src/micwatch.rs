//! 控制台预览视频的「智能音量避让」本地麦克风监听（2026-12-25）：
//! 6.3 的语音避让做在投影窗（hc-display 里的 MicDetector）与内置音乐（hc-media-svc）上；
//! v1.1 投影关着时控制台预览自己出声，所以这里复用同一套 `hc_media::MicDetector`（同一组阈值/迟滞），
//! 由界面按需开/关（视频页开了「智能音量避让」且投影没在播时），状态经 `core://push {kind:'mic'}` 推回前端。
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

struct Watch {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

fn push_mic(app: &AppHandle, available: bool, speaking: bool) {
    let _ = app.emit(
        "core://push",
        json!({"kind": "mic", "data": {"available": available, "speaking": speaking}}),
    );
}

/// 前端 `invoke('micwatch_set', { on: true|false })`：开/关本地麦克风监听。返回 `{ok, available}`。
#[tauri::command]
pub fn micwatch_set(app: AppHandle, on: bool) -> Result<Value, String> {
    let mut g = WATCH
        .lock()
        .map_err(|_| "micwatch lock poisoned".to_string())?;
    if !on {
        if let Some(w) = g.take() {
            w.stop.store(true, Ordering::Relaxed);
            if let Some(j) = w.join {
                let _ = j.join();
            }
        }
        return Ok(json!({"ok": true}));
    }
    if g.is_some() {
        return Ok(json!({"ok": true, "available": true}));
    }
    match hc_media::MicDetector::start() {
        Some(det) => {
            push_mic(&app, true, false);
            let stop = Arc::new(AtomicBool::new(false));
            let stop2 = stop.clone();
            let app2 = app.clone();
            let join = std::thread::Builder::new()
                .name("hc-console-mic".into())
                .spawn(move || {
                    let mut last_sp = false;
                    let mut tick: u32 = 0;
                    while !stop2.load(Ordering::Relaxed) {
                        let sp = det.speaking();
                        tick = tick.wrapping_add(1);
                        // 讲话开始/结束立刻推；平时每 ~500ms 推一次心跳（前端据此判断监听还活着）
                        if sp != last_sp || tick % 5 == 0 {
                            last_sp = sp;
                            push_mic(&app2, true, sp);
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    // det 在这里 drop → MicDetector::drop 停掉录音线程并关设备
                })
                .ok();
            *g = Some(Watch { stop, join });
            Ok(json!({"ok": true, "available": true}))
        }
        None => {
            // 打不开麦克风（没有设备/被占）：推 available=false，界面显示「麦克风不可用」
            push_mic(&app, false, false);
            Ok(json!({"ok": true, "available": false}))
        }
    }
}
