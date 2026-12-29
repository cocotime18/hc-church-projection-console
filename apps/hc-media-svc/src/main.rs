//! hc-media.exe：音频引擎进程（P6-4：背景音乐 BGM / 音频节目 / 闪避）。
//!
//! 参数：`--core <addr> --token <hex>`（缺省读 `%TEMP%/hc-console/runtime.json`）。
//! 启动：连 core → 订阅事件 → `call("media.state")` 取崩溃前 core 留着的最后一份 `MediaState`
//! → 恢复 BGM / 音频节目（曲目、位置、音量、循环、闪避）→ 主循环。
//!
//! core 广播的 `MediaCmd` 事件 payload = `{target, action, args}`：
//! - `bgm`：`play{path?, loop?, volume?} / pause / stop / seek{ms} / volume{value} / loop{on} /
//!   duck{level} / speaking{speaking} / smart{mode: none|duck|pause}`
//! - `audio`：`play{path, loop?, volume?} / pause / stop / seek{ms} / volume{value} / loop{on}`
//! - `duck`：`set{level}`（等价 `bgm.duck`）
//!
//! `volume` 的 `value` 0..1（>1 当百分数 0..100 处理）；`duck` 的 `level` 为百分数 0..100。
//!
//! 上报：每次状态变化 + 播放中每 500ms 调 `media.stateSet{state}`（core 存内存，供重启恢复与界面查询）。
#![forbid(unsafe_code)]

use hc_base::log::Level;
use hc_base::paths::Paths;
use hc_ipc::IpcClient;
use hc_media::{AudioPlayer, BgmPlayer, BgmSmartMode, BgmTrack, MediaEvent};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

fn arg_value(flag: &str) -> Option<String> {
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == flag {
            return it.next();
        }
    }
    None
}

fn warn(msg: &str) {
    eprintln!("hc-media-svc: {msg}");
    hc_base::log::log(Level::Warn, msg);
}

fn info(msg: &str) {
    hc_base::log::log(Level::Info, msg);
}

// ───────────────────────────── 命令行参数读取 ─────────────────────────────

fn source_title(src: &str) -> String {
    let s = src.trim();
    if hc_media::media_source_is_remote(s) {
        // 去掉 query/fragment 后取最后一段作为曲名
        let no_q = s.split(['?', '#']).next().unwrap_or(s);
        let last = no_q.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        let stem = last.rsplit_once('.').map(|(a, _)| a).unwrap_or(last);
        if stem.is_empty() {
            "在线媒体".into()
        } else {
            stem.to_string()
        }
    } else {
        Path::new(s)
            .file_stem()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_string()
    }
}

/// 可播放源：http/https 直链或存在的本地文件。
fn is_playable_source(src: &str) -> bool {
    let s = src.trim();
    !s.is_empty() && (hc_media::media_source_is_remote(s) || Path::new(s).is_file())
}

fn num_arg(args: &Value, keys: &[&str]) -> Option<f32> {
    for k in keys {
        if let Some(v) = args.get(*k) {
            if let Some(f) = v.as_f64() {
                return Some(f as f32);
            }
            if let Some(s) = v.as_str() {
                if let Ok(f) = s.trim().parse::<f32>() {
                    return Some(f);
                }
            }
        }
    }
    None
}

fn ms_arg(args: &Value) -> Result<i64, String> {
    num_arg(args, &["ms", "position_ms", "value"])
        .map(|v| v.round() as i64)
        .ok_or_else(|| "缺少 ms".to_string())
}

fn bool_arg(args: &Value, keys: &[&str], default: bool) -> bool {
    for k in keys {
        if let Some(v) = args.get(*k) {
            if let Some(b) = v.as_bool() {
                return b;
            }
            if let Some(n) = v.as_i64() {
                return n != 0;
            }
        }
    }
    default
}

/// 音量参数：0..1 直接用；>1 视为百分数（旧界面滑块 0~100）。
fn volume_arg(args: &Value) -> Option<f32> {
    num_arg(args, &["value", "volume"]).map(|v| {
        if !v.is_finite() {
            0.0
        } else if v > 1.0 {
            (v / 100.0).clamp(0.0, 1.0)
        } else {
            v.clamp(0.0, 1.0)
        }
    })
}

fn mode_from_str(s: &str) -> BgmSmartMode {
    match s.to_ascii_lowercase().as_str() {
        "duck" | "smartduck" | "smart_duck" => BgmSmartMode::Duck,
        "pause" | "smartpause" | "smart_pause" => BgmSmartMode::Pause,
        _ => BgmSmartMode::None,
    }
}

fn mode_str(m: BgmSmartMode) -> &'static str {
    match m {
        BgmSmartMode::None => "none",
        BgmSmartMode::Duck => "duck",
        BgmSmartMode::Pause => "pause",
    }
}

// ───────────────────────────── 音频节目播放器（媒体进程内独立一路） ─────────────────────────────

struct AudioItem {
    path: String,
    title: String,
    player: AudioPlayer,
    volume: f32,
    loop_play: bool,
}

// ───────────────────────────── 媒体服务状态机（可单测） ─────────────────────────────

struct Service {
    bgm: BgmPlayer,
    /// 当前 BGM 曲目源文件（`bgm.play{path}` 给的；重启恢复靠它）
    bgm_path: Option<String>,
    bgm_loop: bool,
    audio: Option<AudioItem>,
    /// 智能暂停/避让的麦克风状态：off / listening / unavailable（前端「麦克风不可用」「监听中」状态显示用）
    mic_state: &'static str,
}

impl Service {
    fn new() -> Service {
        Service {
            bgm: BgmPlayer::new(),
            bgm_path: None,
            bgm_loop: false,
            audio: None,
            mic_state: "off",
        }
    }

    fn bgm_json(&self) -> Value {
        let st = self.bgm.state();
        json!({
            "path": self.bgm_path,
            "index": st.index,
            "title": st.title,
            "playing": st.playing,
            "ducked": st.ducked,
            "position_ms": st.position_ms,
            "duration_ms": st.duration_ms,
            "volume": st.volume,
            "effective_volume": st.effective_volume,
            "duck_level": self.bgm.duck_level(),
            "speaking": self.bgm.speaking(),
            "holding": self.bgm.holding(),
            "mic": self.mic_state,
            "smart_mode": mode_str(self.bgm.smart_mode()),
            "loop": st.looping,
        })
    }

    fn audio_json(&self) -> Value {
        match &self.audio {
            None => Value::Null,
            Some(a) => json!({
                "path": a.path,
                "title": a.title,
                "playing": a.player.is_playing(),
                "position_ms": a.player.position_ms(),
                "duration_ms": a.player.duration_ms(),
                "volume": a.volume,
                "loop": a.loop_play,
            }),
        }
    }

    /// `MediaState`：顶层摘要（`MediaState{曲目, position, volume, playing, ducked}`）
    /// + 明细 `bgm` / `audio`（崩溃恢复用）。
    fn state_json(&self) -> Value {
        let bgm = self.bgm_json();
        let audio = self.audio_json();
        let audio_playing = self
            .audio
            .as_ref()
            .map(|a| a.player.is_playing())
            .unwrap_or(false);
        let target = if audio_playing {
            "audio"
        } else if self.bgm.is_playing() {
            "bgm"
        } else if self.audio.is_some() {
            "audio"
        } else if self.bgm.index() >= 0 {
            "bgm"
        } else {
            "none"
        };
        let cur = if target == "audio" { &audio } else { &bgm };
        json!({
            "target": target,
            "title": cur.get("title").cloned().unwrap_or(Value::Null),
            "position_ms": cur.get("position_ms").cloned().unwrap_or(json!(0)),
            "volume": cur.get("volume").cloned().unwrap_or(json!(0.0)),
            "playing": cur.get("playing").cloned().unwrap_or(json!(false)),
            "ducked": bgm.get("ducked").cloned().unwrap_or(json!(false)),
            "bgm": bgm,
            "audio": audio,
        })
    }

    /// 去掉会随时间变的字段后的状态指纹（变了就立刻上报，不变化不刷 core）。
    fn signature(&self) -> Value {
        let mut s = self.state_json();
        if let Some(o) = s.as_object_mut() {
            o.remove("position_ms");
            o.remove("target");
        }
        if let Some(b) = s.get_mut("bgm").and_then(Value::as_object_mut) {
            b.remove("position_ms");
            b.remove("effective_volume");
        }
        if let Some(a) = s.get_mut("audio").and_then(Value::as_object_mut) {
            a.remove("position_ms");
        }
        s
    }

    fn any_playing(&self) -> bool {
        self.bgm.is_playing() || self.audio.as_ref().is_some_and(|a| a.player.is_playing())
    }

    fn poll_players(&mut self) {
        while let Some(ev) = self.bgm.poll() {
            if let MediaEvent::Error(e) = ev {
                warn(&format!("BGM 播放错误: {e}"));
            }
        }
        if let Some(a) = &self.audio {
            while let Some(ev) = a.player.poll() {
                if let MediaEvent::Error(e) = ev {
                    warn(&format!("音频节目播放错误: {e}"));
                }
            }
        }
    }

    // ── 命令执行 ──

    fn apply_cmd(&mut self, target: &str, action: &str, args: &Value) -> Result<(), String> {
        let empty = Value::Null;
        let args = if args.is_object() { args } else { &empty };
        match (target, action) {
            ("bgm", "play") => self.bgm_play(args),
            ("bgm", "pause") => {
                self.bgm.pause();
                Ok(())
            }
            ("bgm", "stop") => {
                self.bgm.stop();
                Ok(())
            }
            ("bgm", "seek") => {
                self.bgm.seek(ms_arg(args)?);
                Ok(())
            }
            ("bgm", "volume") => {
                self.bgm
                    .set_volume(volume_arg(args).ok_or("bgm.volume 缺少 value")?);
                Ok(())
            }
            ("bgm", "loop") => {
                let on = bool_arg(args, &["on", "loop", "value"], true);
                self.bgm_loop = on;
                self.bgm.set_loop(on);
                Ok(())
            }
            ("bgm", "duck") | ("duck", "set") | ("duck", "level") => {
                let level = num_arg(args, &["level", "value"]).ok_or("duck 缺少 level（0~100）")?;
                self.bgm.set_duck_level(level);
                Ok(())
            }
            ("bgm", "speaking") | ("mic", "speaking") => {
                let sp = bool_arg(args, &["speaking", "on", "value"], false);
                self.bgm.set_speaking(sp);
                Ok(())
            }
            ("bgm", "smart") | ("bgm", "smartMode") => {
                let mode = args.get("mode").and_then(Value::as_str).unwrap_or("none");
                self.bgm.set_smart_mode(mode_from_str(mode));
                Ok(())
            }
            ("audio", "play") => self.audio_play(args),
            ("audio", "pause") => {
                if let Some(a) = &self.audio {
                    a.player.pause();
                }
                Ok(())
            }
            ("audio", "stop") => {
                self.audio = None;
                Ok(())
            }
            ("audio", "seek") => {
                let ms = ms_arg(args)?;
                if let Some(a) = &self.audio {
                    a.player.seek(ms);
                }
                Ok(())
            }
            ("audio", "volume") => {
                let v = volume_arg(args).ok_or("audio.volume 缺少 value")?;
                if let Some(a) = &mut self.audio {
                    a.volume = v;
                    a.player.set_volume(v);
                }
                Ok(())
            }
            ("audio", "loop") => {
                let on = bool_arg(args, &["on", "loop", "value"], true);
                if let Some(a) = &mut self.audio {
                    a.loop_play = on;
                    a.player.set_loop(on);
                }
                Ok(())
            }
            _ => Err(format!("未知媒体命令 {target}.{action}")),
        }
    }

    fn bgm_play(&mut self, args: &Value) -> Result<(), String> {
        if let Some(l) = args.get("loop").and_then(Value::as_bool) {
            self.bgm_loop = l;
            self.bgm.set_loop(l);
        }
        if let Some(v) = volume_arg(args) {
            self.bgm.set_volume(v);
        }
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(p) = path {
            if self.bgm_path.as_deref() == Some(p.as_str()) && self.bgm.current_track().is_some() {
                // 同一首：继续/重播都交给 BgmPlayer::play（暂停处继续；播完/停止后从头）
                self.bgm.play().map_err(|e| e.to_string())?;
                return Ok(());
            }
            let title = source_title(&p);
            self.bgm.set_playlist(vec![BgmTrack {
                title,
                src: p.clone(),
            }]);
            self.bgm.play_index(0).map_err(|e| e.to_string())?;
            self.bgm_path = Some(p);
            return Ok(());
        }
        self.bgm.play().map_err(|e| e.to_string())
    }

    fn audio_play(&mut self, args: &Value) -> Result<(), String> {
        if let Some(v) = volume_arg(args) {
            if let Some(a) = &mut self.audio {
                a.volume = v;
                a.player.set_volume(v);
            }
        }
        if let Some(l) = args.get("loop").and_then(Value::as_bool) {
            if let Some(a) = &mut self.audio {
                a.loop_play = l;
                a.player.set_loop(l);
            }
        }
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let Some(p) = path else {
            if let Some(a) = &self.audio {
                a.player.play();
                return Ok(());
            }
            return Err("audio.play 缺少 path".into());
        };
        if let Some(a) = &self.audio {
            if a.path == p {
                a.player.play();
                return Ok(());
            }
        }
        self.audio = None; // 停掉上一路音频节目（Drop = stop + join）
        let player = AudioPlayer::open_source(&p).map_err(|e| e.to_string())?;
        let volume = volume_arg(args).unwrap_or(1.0);
        let loop_play = args.get("loop").and_then(Value::as_bool).unwrap_or(false);
        player.set_volume(volume);
        player.set_loop(loop_play);
        player.play();
        let title = source_title(&p);
        self.audio = Some(AudioItem {
            path: p,
            title,
            player,
            volume,
            loop_play,
        });
        Ok(())
    }

    /// 崩溃恢复：按 core 里留着的 `MediaState`（`{bgm, audio}` 明细）恢复曲目/位置/音量/循环/闪避。
    /// 返回恢复成功的项数。
    fn restore(&mut self, state: &Value) -> usize {
        let mut restored = 0usize;
        if let Some(b) = state.get("bgm").filter(|v| v.is_object()) {
            let path = b.get("path").and_then(Value::as_str).unwrap_or("");
            if is_playable_source(path) {
                let loop_play = b.get("loop").and_then(Value::as_bool).unwrap_or(false);
                self.bgm_loop = loop_play;
                self.bgm.set_loop(loop_play);
                if let Some(v) = b.get("volume").and_then(Value::as_f64) {
                    self.bgm.set_volume(v as f32);
                }
                if let Some(l) = b.get("duck_level").and_then(Value::as_f64) {
                    self.bgm.set_duck_level(l as f32);
                }
                if let Some(sp) = b.get("speaking").and_then(Value::as_bool) {
                    self.bgm.set_speaking(sp);
                }
                if let Some(m) = b.get("smart_mode").and_then(Value::as_str) {
                    self.bgm.set_smart_mode(mode_from_str(m));
                }
                let title = b
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                self.bgm.set_playlist(vec![BgmTrack {
                    title,
                    src: path.to_string(),
                }]);
                match self.bgm.play_index(0) {
                    Ok(()) => {
                        self.bgm_path = Some(path.to_string());
                        let playing = b.get("playing").and_then(Value::as_bool).unwrap_or(false);
                        if !playing {
                            self.bgm.pause();
                        }
                        let pos = b.get("position_ms").and_then(Value::as_i64).unwrap_or(0);
                        if pos > 0 {
                            self.bgm.seek(pos);
                            wait_seek_landed(pos, || self.bgm.position_ms());
                        }
                        restored += 1;
                    }
                    Err(e) => warn(&format!("恢复 BGM 失败 {path}: {e}")),
                }
            } else if !path.is_empty() {
                warn(&format!("恢复 BGM 跳过（文件不存在）: {path}"));
            }
        }
        if let Some(a) = state.get("audio").filter(|v| v.is_object()) {
            let path = a.get("path").and_then(Value::as_str).unwrap_or("");
            if is_playable_source(path) {
                match AudioPlayer::open_source(path) {
                    Ok(player) => {
                        let volume = a
                            .get("volume")
                            .and_then(Value::as_f64)
                            .map(|v| v as f32)
                            .unwrap_or(1.0);
                        let loop_play = a.get("loop").and_then(Value::as_bool).unwrap_or(false);
                        player.set_volume(volume);
                        player.set_loop(loop_play);
                        let playing = a.get("playing").and_then(Value::as_bool).unwrap_or(false);
                        if playing {
                            player.play();
                        }
                        let pos = a.get("position_ms").and_then(Value::as_i64).unwrap_or(0);
                        if pos > 0 {
                            player.seek(pos);
                        }
                        if !playing {
                            player.pause();
                        }
                        if pos > 0 {
                            wait_seek_landed(pos, || player.position_ms());
                        }
                        let title = a
                            .get("title")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                Path::new(path)
                                    .file_stem()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("")
                                    .to_string()
                            });
                        self.audio = Some(AudioItem {
                            path: path.to_string(),
                            title,
                            player,
                            volume,
                            loop_play,
                        });
                        restored += 1;
                    }
                    Err(e) => warn(&format!("恢复音频节目失败 {path}: {e}")),
                }
            }
        }
        restored
    }
}

// ───────────────────────────── 进程主循环（连 core / 断线重连） ─────────────────────────────

/// 首次连接解析：显式参数优先，否则等 runtime.json（最多 15s；等待期间喂主循环心跳）。
async fn resolve_target(core: Option<String>, token: Option<String>) -> Option<(String, String)> {
    let (a, t) = tokio::task::spawn_blocking(move || hc_base::runtime::resolve_target(core, token))
        .await
        .unwrap_or_default();
    if a.is_empty() || t.is_empty() {
        None
    } else {
        Some((a, t))
    }
}

/// B1：断线重连优先读 runtime.json（core 重启换端口），失败才回退到启动显式参数。
async fn resolve_reconnect_target(
    core: Option<String>,
    token: Option<String>,
) -> Option<(String, String)> {
    let (a, t) = tokio::task::spawn_blocking(move || {
        hc_base::runtime::resolve_reconnect_target(core, token)
    })
    .await
    .unwrap_or_default();
    if a.is_empty() || t.is_empty() {
        None
    } else {
        Some((a, t))
    }
}

/// 等 seek 落地（最多 500ms）：让崩溃恢复后的**首次上报**就是恢复后的位置而不是 0
/// （seek 由音频线程异步处理，通常 ≤20ms 生效）。
fn wait_seek_landed(pos: i64, mut cur: impl FnMut() -> i64) {
    if pos <= 0 {
        return;
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(500) {
        if cur() >= pos - 100 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// 媒体主循环本身就是 RPC 调用方：等待 core 响应期间每 300ms 继续喂心跳，避免把「等 RPC」误判成主循环卡死。
async fn call_with_beat(c: &IpcClient, cmd: &str, args: Value) -> Result<Value, hc_ipc::IpcError> {
    let fut = c.call(cmd, args);
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return r,
            _ = tokio::time::sleep(Duration::from_millis(300)) => hc_base::watch::beat(),
        }
    }
}

async fn run_session(c: &IpcClient) {
    let mut evs = c.subscribe();
    let mut svc = Service::new();
    // 避让音量以 settings.duckLevel 为准（默认 10%；以前 media-svc 自己停在 70%，「智能音量避让」几乎听不出变化）。
    // 先读 settings，再恢复 core 的 MediaState：同一场运行里现场改过 duck（或崩溃重启续播）时，以 core 记住的运行值为准。
    match call_with_beat(c, "settings.get", json!({})).await {
        Ok(s) => {
            if let Some(n) = s.get("duckLevel").and_then(Value::as_f64) {
                svc.bgm.set_duck_level(n as f32);
                info(&format!("避让音量按 settings.duckLevel = {n}%"));
            }
        }
        Err(e) => warn(&format!("取 settings.get 失败（避让音量用默认值）: {e}")),
    }
    // 崩溃恢复：core 存着上一次上报的 MediaState（曲目 / 位置 / 音量 / 循环 / 闪避）
    match call_with_beat(c, "media.state", json!({})).await {
        Ok(v) => {
            let state = v.get("state").cloned().unwrap_or(Value::Null);
            if state.is_object() {
                let n = svc.restore(&state);
                info(&format!("media-svc 启动：按 MediaState 恢复 {n} 路播放"));
            }
        }
        Err(e) => warn(&format!("取 media.state 失败: {e}")),
    }
    let mut last_state: Option<Value> = None;
    let mut last_sig: Option<Value> = None;
    // 麦克风讲话检测：**默认不开**（不占麦克风、系统不亮「正在录音」）——只有「智能暂停 / 智能音量避让」开着且 BGM 正在播放/被挂起时才懒打开，关掉即 Drop 释放（waveInClose）。
    let mic_disabled = std::env::var("HC_DISABLE_MIC").ok().as_deref() == Some("1");
    let mut mic: Option<hc_media::MicDetector> = None;
    let mut mic_mode_prev = BgmSmartMode::None;
    let mut mic_last_detected = false;
    let mut mic_retry_at: Option<Instant> = None;
    let mut mic_fail_logged = false;
    let mut dirty = true;
    let mut last_report = Instant::now() - Duration::from_secs(10);
    // 命令后的「补报」：seek/stop 等由音频线程异步落地（≤20ms 才生效），150ms 后再对一次状态
    let mut settle_at: Option<Instant> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        hc_base::watch::beat();
        let mut disconnected = false;
        tokio::select! {
            ev = evs.recv() => match ev {
                Ok(ev) => {
                    if ev.name == "MediaCmd" {
                        let target = ev.payload.get("target").and_then(Value::as_str).unwrap_or("").to_string();
                        let action = ev.payload.get("action").and_then(Value::as_str).unwrap_or("").to_string();
                        let args = ev.payload.get("args").cloned().unwrap_or(Value::Null);
                        match svc.apply_cmd(&target, &action, &args) {
                            Ok(()) => dirty = true,
                            Err(e) => warn(&format!("命令 {target}.{action} 失败: {e}")),
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => disconnected = true,
            },
            _ = tick.tick() => {
                // 100ms 推进 BGM 闪避补间（讲话压低 260ms / 恢复 1100ms）
                svc.bgm.tick(100);
                // 麦克风讲话检测驱动智能闪避/智能暂停：Duck 用普通讲话，Pause 只认强讲话。
                // 只在检测结果发生翻转时写入（入口不覆盖手动 bgm.speaking 状态，避免静音麦克风立刻清零）。
                let mode = svc.bgm.smart_mode();
                // 6.3 `musicNeedsMic`：智能模式开着、且音乐在播 / 被智能暂停挂着，才需要开麦；
                // 没歌在播时不开麦（不亮系统麦克风占用，也不白起检测线程）。
                let need_mic = mode != BgmSmartMode::None
                    && (svc.bgm.is_playing() || svc.bgm.holding());
                if !need_mic {
                    if mic.take().is_some() {
                        info("麦克风监听已关闭（智能模式关或音乐未播放）");
                    }
                    if svc.bgm.speaking() || svc.bgm.holding() {
                        svc.bgm.set_speaking(false);
                    }
                    if svc.mic_state != "off" {
                        svc.mic_state = "off";
                        dirty = true;
                    }
                    mic_mode_prev = BgmSmartMode::None;
                    mic_last_detected = false;
                    mic_retry_at = None;
                    mic_fail_logged = false;
                } else if mic_disabled {
                    // 测试/禁用麦克风：明确告诉界面「麦克风不可用」，不要假装已开
                    if svc.mic_state != "unavailable" {
                        svc.mic_state = "unavailable";
                        dirty = true;
                    }
                } else if mic.is_none() {
                    let now = Instant::now();
                    if mic_retry_at.map_or(true, |t| now >= t) {
                        mic = hc_media::MicDetector::start();
                        if mic.is_some() {
                            if svc.mic_state != "listening" {
                                svc.mic_state = "listening";
                                dirty = true;
                            }
                            mic_retry_at = None;
                            mic_fail_logged = false;
                            info("麦克风监听已开启（智能暂停/智能音量避让）");
                        } else {
                            if svc.mic_state != "unavailable" {
                                svc.mic_state = "unavailable";
                                dirty = true;
                            }
                            mic_retry_at = Some(now + Duration::from_secs(3));
                            if !mic_fail_logged {
                                mic_fail_logged = true;
                                warn("麦克风打不开（麦克风被占用/系统禁止访问）：智能暂停与避让暂不可用");
                            }
                        }
                    }
                }
                if let Some(m) = mic.as_ref() {
                    let detected = match mode {
                        BgmSmartMode::Duck => m.speaking(),
                        BgmSmartMode::Pause => m.strong(),
                        BgmSmartMode::None => false,
                    };
                    // 进模式/第一次开麦时也要把当前判定写下去（否则刚开智能模式就讲话那一下不生效）
                    if mic_mode_prev != mode || detected != mic_last_detected {
                        if detected != mic_last_detected {
                            info(&format!(
                                "麦克风检测变化：{}（模式={}）",
                                if detected { "讲话中" } else { "安静" },
                                mode_str(mode)
                            ));
                        }
                        mic_mode_prev = mode;
                        mic_last_detected = detected;
                        svc.bgm.set_speaking(detected);
                    }
                }
                if !c.is_connected() {
                    disconnected = true;
                }
            }
        }
        svc.poll_players();
        let sig = svc.signature();
        if last_sig.as_ref() != Some(&sig) {
            last_sig = Some(sig);
            dirty = true;
        }
        let due =
            dirty || (svc.any_playing() && last_report.elapsed() >= Duration::from_millis(500));
        if due {
            let st = svc.state_json();
            if last_state.as_ref() != Some(&st) {
                match call_with_beat(c, "media.stateSet", json!({ "state": st.clone() })).await {
                    Ok(_) => last_state = Some(st),
                    Err(e) => warn(&format!("上报 MediaState 失败: {e}")),
                }
            }
            last_report = Instant::now();
            dirty = false;
            settle_at = Some(Instant::now() + Duration::from_millis(150));
        } else if settle_at.is_some_and(|at| Instant::now() >= at) {
            settle_at = None;
            let st = svc.state_json();
            if last_state.as_ref() != Some(&st) {
                match call_with_beat(c, "media.stateSet", json!({ "state": st.clone() })).await {
                    Ok(_) => last_state = Some(st),
                    Err(e) => warn(&format!("上报 MediaState 失败: {e}")),
                }
            }
        }
        if disconnected {
            break;
        }
    }
}

fn main() {
    if std::env::args().any(|a| a == "--version") {
        println!(
            "{} {} (hc-media-svc)",
            hc_base::config::APP_NAME,
            hc_base::config::APP_VERSION
        );
        return;
    }
    hc_base::watch::spawn_guards_from_env();
    let core_arg = arg_value("--core");
    let token_arg = arg_value("--token");
    if let Ok(p) = Paths::discover() {
        let _ = hc_base::log::init("media", &p.logs_dir, Level::Info);
    }
    info("media-svc 启动");
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("hc-media-svc: tokio runtime: {e}");
            std::process::exit(5);
        }
    };
    rt.block_on(async move {
        let mut first = true;
        loop {
            hc_base::watch::beat();
            let is_first = first;
            first = false;
            let resolved = if is_first {
                resolve_target(core_arg.clone(), token_arg.clone()).await
            } else {
                resolve_reconnect_target(core_arg.clone(), token_arg.clone()).await
            };
            let Some((addr, token)) = resolved else {
                tokio::time::sleep(Duration::from_millis(300)).await;
                continue;
            };
            let wait = if is_first {
                Duration::from_secs(10)
            } else {
                Duration::from_millis(800)
            };
            let c = match IpcClient::connect_with_retry(&addr, &token, "media", wait).await {
                Ok(c) => c,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    continue;
                }
            };
            info(&format!("已连上 core {addr}"));
            run_session(&c).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arg_parsers_and_modes() {
        assert_eq!(volume_arg(&json!({"value": 0.5})), Some(0.5));
        assert_eq!(volume_arg(&json!({"volume": 80})), Some(0.8));
        assert_eq!(volume_arg(&json!({"value": "40"})), Some(0.4));
        assert_eq!(volume_arg(&json!({"value": 200})), Some(1.0));
        assert_eq!(volume_arg(&json!({"value": -1})), Some(0.0));
        assert_eq!(volume_arg(&json!({})), None);
        assert_eq!(ms_arg(&json!({"ms": 1500})).unwrap(), 1500);
        assert_eq!(ms_arg(&json!({"position_ms": 250})).unwrap(), 250);
        assert!(ms_arg(&json!({})).is_err());
        assert!(bool_arg(&json!({"on": true}), &["on"], false));
        assert!(bool_arg(&json!({"on": 1}), &["on"], false));
        assert!(!bool_arg(&json!({}), &["on"], false));
        assert_eq!(mode_from_str("duck"), BgmSmartMode::Duck);
        assert_eq!(mode_from_str("smartPause"), BgmSmartMode::Pause);
        assert_eq!(mode_from_str(""), BgmSmartMode::None);
        assert_eq!(mode_str(BgmSmartMode::Duck), "duck");
    }

    #[test]
    fn service_state_and_unknown_cmd() {
        let mut svc = Service::new();
        let st = svc.state_json();
        assert_eq!(st["target"], "none");
        assert!(!st["playing"].as_bool().unwrap());
        assert!(st["audio"].is_null());
        assert!((st["bgm"]["volume"].as_f64().unwrap() - 0.8).abs() < 1e-6);
        assert!((st["bgm"]["duck_level"].as_f64().unwrap() - 70.0).abs() < 1e-6);
        assert_eq!(st["bgm"]["smart_mode"], "none");
        assert!(svc
            .apply_cmd("bgm", "nope", &json!({}))
            .unwrap_err()
            .contains("未知媒体命令"));
        assert!(svc.apply_cmd("bgm", "volume", &json!({})).is_err());
        assert!(svc.apply_cmd("audio", "play", &json!({})).is_err());
        // duck / speaking 在无播放器时也更新状态
        svc.apply_cmd("bgm", "duck", &json!({"level": 30})).unwrap();
        assert_eq!(svc.state_json()["bgm"]["duck_level"], 30.0);
        svc.apply_cmd("duck", "set", &json!({"level": 50})).unwrap();
        assert_eq!(svc.state_json()["bgm"]["duck_level"], 50.0);
        svc.apply_cmd("bgm", "speaking", &json!({"speaking": true}))
            .unwrap();
        svc.apply_cmd("bgm", "smart", &json!({"mode": "duck"}))
            .unwrap();
        assert_eq!(svc.state_json()["bgm"]["speaking"], true);
        assert_eq!(svc.state_json()["bgm"]["smart_mode"], "duck");
        assert_eq!(svc.state_json()["bgm"]["ducked"], true);
        assert!(
            (svc.state_json()["bgm"]["effective_volume"]
                .as_f64()
                .unwrap()
                - 0.5)
                .abs()
                < 1e-6
        );
    }
}
