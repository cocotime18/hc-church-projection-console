//! 投影窗的媒体播放（P5-10 起；P6-5 补齐播放规则）：
//! 按当前 `RenderDoc` 判定要播什么（视频节目 / 音频节目 / 背景视频），维护 `hc-media` 的
//! `VideoPlayer` / `AudioPlayer`，把解出的视频帧注入 `StageRenderer` 对应槽位。
//!
//! 播放规则（docs/06 §3.3，照旧版 `02-schedule-templates-p4.js` 2026-12-16 老板定口径）：
//! - 视频节目（`is_video` + `video_src`）→ `VideoSlot::Item`（contain + 黑底，不压暗），音轨走自己的音频（不受 bgSound 管）；
//! - 音频节目（`is_audio` + `audio_src`）→ 只出声，画面照常；
//! - 背景视频（`bg` 非空且不是图片扩展名；`pageBgs[i]` 优先已由 `hc-model::page` 落到 `RenderDoc.bg`）→
//!   `VideoSlot::Bg`（cover 铺满，循环）；**所有背景视频默认静音**，仅当
//!   `settings.bgSound[bgPathKey(路径)] === true`（旧版右键「开启声音」，按文件记）时出声。

use hc_base::log::Level;
use hc_base::paths::Paths;
use hc_media::{AudioPlayer, MediaEvent, VideoPlayer};
use hc_model::Settings;
use hc_stage::{BgraBitmap, RenderDoc, StageRenderer, VideoSlot};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// W9b-2（A1）：节目视频「智能音量避让」时降到多少（6.3 `VD_DUCK_VOL` 默认 0.10）。
pub const DUCK_VOL: f32 = 0.10;

/// 一页的媒体播放计划（纯数据，可单测）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PageMedia {
    /// (注入槽位, 已解析的可用路径)
    pub video: Option<(VideoSlot, String)>,
    /// 音频路径（视频节目音轨 / 音频节目 / 出声的背景视频音轨）
    pub audio: Option<String>,
    /// W9b-2（A1）：这是「节目」视频/音频（媒体播放条可控制），不是背景视频
    pub item: bool,
    /// 6.3 `p.loop`（节目视频/音频是否循环；背景视频恒循环）
    pub loop_on: bool,
    /// 6.3 `p.volume`（0..1；缺省 80/100 = 0.8）
    pub volume: f32,
    /// 6.3 `p.smartDuck`（智能音量避让）
    pub smart_duck: bool,
}

/// 6.3 `p.volume == null ? 80 : p.volume`（百分数 → 0..1）。
fn item_volume(doc: &RenderDoc) -> f32 {
    (doc.media_volume.unwrap_or(80.0) / 100.0).clamp(0.0, 1.0) as f32
}

/// 图片扩展名判定（背景是图片就不当视频解）。
pub fn is_image_path(src: &str) -> bool {
    let ext = Path::new(src)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "jfif" | "jpe"
    )
}

/// 把节目里的媒体路径解析成本机存在的文件：绝对路径 / `assets/` 相对（同图片块）→ 旧版 `D:/date` 映射。
pub fn resolve_media(paths: &Paths, src: &str) -> Option<PathBuf> {
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    if let Some(p) = hc_stage::draw::resolve_image(Some(&paths.assets_root), src) {
        if p.is_file() {
            return Some(p);
        }
    }
    let alt = paths.normalize_media_path(src);
    if alt.is_file() {
        return Some(alt);
    }
    None
}

/// 媒体源解析：http/https 直链原样返回；本地路径按 [`resolve_media`] 解析。
pub fn resolve_media_source(paths: &Paths, src: &str) -> Option<String> {
    let s = src.trim();
    if s.is_empty() {
        return None;
    }
    if hc_media::media_source_is_remote(s) {
        return Some(s.to_string());
    }
    resolve_media(paths, s).map(|p| p.to_string_lossy().to_string())
}

/// `settings.bgSound` 的键口径（旧版 `bgPathKey`）：去 `file:///` 前缀并解码 `%XX`、反斜杠转 `/`、转小写。
pub fn bg_path_key(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.as_bytes()
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"file:///"))
    {
        s = percent_decode(&s[8..]);
    }
    s.replace('\\', "/").to_lowercase()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 背景视频是否出声（旧版 `bgSoundOnFor(f)`：`settings.bgSound[key] === true`，其余一律静音）。
/// 键候选：解析后的绝对路径 + 原始 `src`（旧版相对名会先 resolve 成绝对路径再取 key）。
pub fn bg_sound_enabled(settings: Option<&Settings>, resolved: &Path, raw_src: &str) -> bool {
    let Some(s) = settings else {
        return false;
    };
    let abs = resolved.to_string_lossy();
    for cand in [abs.as_ref(), raw_src] {
        let k = bg_path_key(cand);
        if !k.is_empty() && s.bg_sound.get(&k).copied().unwrap_or(false) {
            return true;
        }
    }
    false
}

/// 当前页要播的视频/音频（按 docs/06 §3.3 的规则）。
pub fn page_media(doc: &RenderDoc, paths: &Paths, settings: Option<&Settings>) -> PageMedia {
    // 1) 视频节目：自身 src → Item 槽位 + 自己的音轨
    if doc.is_video {
        if let Some(src) = doc.video_src.as_deref() {
            if let Some(s) = resolve_media_source(paths, src) {
                return PageMedia {
                    video: Some((VideoSlot::Item, s.clone())),
                    audio: Some(s),
                    item: true,
                    loop_on: doc.media_loop,
                    volume: item_volume(doc),
                    smart_duck: doc.media_smart_duck,
                };
            }
        }
    }
    // 2) 音频节目：投屏端出声、画面不动
    if doc.is_audio {
        if let Some(src) = doc.audio_src.as_deref() {
            if let Some(s) = resolve_media_source(paths, src) {
                return PageMedia {
                    video: None,
                    audio: Some(s),
                    item: true,
                    loop_on: doc.media_loop,
                    volume: item_volume(doc),
                    smart_duck: doc.media_smart_duck,
                };
            }
        }
    }
    // 3) 背景视频：`bg` 非空且不是图片（`pageBgs[i]` 优先已由 hc-model::page 落入 `doc.bg`）
    let bg = doc.bg.trim();
    if !bg.is_empty() && !is_image_path(bg) {
        if let Some(p) = resolve_media(paths, bg) {
            let s = p.to_string_lossy().to_string();
            // 旧版 2026-12-16 口径：所有背景视频默认静音，settings.bgSound[路径键]===true 才出声
            //（不再按 poem/文本页写死例外；视频节目不走这里，仍走自己音轨）。
            let sound = bg_sound_enabled(settings, &p, bg);
            return PageMedia {
                video: Some((VideoSlot::Bg, s.clone())),
                audio: if sound { Some(s) } else { None },
                item: false,
                loop_on: true,
                volume: 1.0,
                smart_duck: false,
            };
        }
    }
    PageMedia::default()
}

fn log_warn(msg: &str) {
    eprintln!("hc-display: {msg}");
    hc_base::log::log(Level::Warn, msg);
}

struct ActiveVideo {
    slot: VideoSlot,
    path: String,
    player: VideoPlayer,
}

struct ActiveAudio {
    path: String,
    player: AudioPlayer,
}

/// 投影窗媒体引擎：持有当前在播的视频/音频播放器（全部在投影窗进程内）。
/// W9b-2（A1）：加节目视频/音频的播放控制（媒体播放条）：暂停/跳转/循环/音量/停止/智能音量避让。
pub struct MediaEngine {
    video: Option<ActiveVideo>,
    audio: Option<ActiveAudio>,
    /// 当前在播的是「节目」视频/音频（媒体条可控制），不是背景视频
    item: bool,
    /// "video" / "audio" / ""
    kind: &'static str,
    /// 6.3 p.loop / p.volume / p.smartDuck（最近一次 sync 带入；媒体条改后下一拍 sync 也会带回来）
    loop_on: bool,
    volume: f32,
    smart_duck: bool,
    /// 麦克风（display 主循环喂）：是否可用 + 是否在讲话
    mic_ok: bool,
    speaking: bool,
    /// A1：运行时避让音量（6.3 VD_DUCK_VOL；0..=0.70，默认 DUCK_VOL=0.10，由 duckPanel 滑块改）
    duck_vol: f32,
}

impl Default for MediaEngine {
    fn default() -> MediaEngine {
        MediaEngine {
            video: None,
            audio: None,
            item: false,
            kind: "",
            loop_on: false,
            volume: 0.0,
            smart_duck: false,
            mic_ok: false,
            speaking: false,
            duck_vol: DUCK_VOL,
        }
    }
}

impl MediaEngine {
    pub fn new() -> MediaEngine {
        MediaEngine::default()
    }

    /// 把播放器同步到 `plan`（同一路径不重启；换了源就停旧的、开新的、清空视频帧槽位）。
    /// 返回 true 表示画面槽位变过（调用方应重绘）。`plan` 为空 = 全部停止。
    pub fn sync(&mut self, plan: &PageMedia, renderer: &mut StageRenderer) -> bool {
        let mut changed = false;
        self.item = plan.item;
        self.loop_on = plan.loop_on;
        self.volume = plan.volume;
        self.smart_duck = plan.smart_duck;
        self.kind = if !plan.item {
            ""
        } else if matches!(&plan.video, Some((VideoSlot::Item, _))) {
            "video"
        } else if plan.audio.is_some() {
            "audio"
        } else {
            ""
        };
        // ── 视频 ──
        let same_video = match (&self.video, &plan.video) {
            (Some(a), Some((slot, path))) => a.slot == *slot && a.path == *path,
            (None, None) => true,
            _ => false,
        };
        if !same_video {
            if let Some(old) = self.video.take() {
                drop(old.player);
            }
            renderer.clear_video_frame(VideoSlot::Bg);
            renderer.clear_video_frame(VideoSlot::Item);
            if let Some((slot, path)) = &plan.video {
                match VideoPlayer::open_source(path) {
                    Ok(p) => {
                        // 6.3：节目视频 el.loop = !!p.loop（缺省不循环）；背景视频恒循环
                        p.set_loop(if plan.item { plan.loop_on } else { true });
                        p.play();
                        self.video = Some(ActiveVideo {
                            slot: *slot,
                            path: path.clone(),
                            player: p,
                        });
                    }
                    Err(e) => log_warn(&format!("视频打开失败 {path}: {e}")),
                }
            }
            changed = true;
        }
        // ── 音频 ──
        let same_audio = match (&self.audio, &plan.audio) {
            (Some(a), Some(path)) => a.path == *path,
            (None, None) => true,
            _ => false,
        };
        if !same_audio {
            if let Some(old) = self.audio.take() {
                drop(old.player);
            }
            if let Some(path) = &plan.audio {
                match AudioPlayer::open_source(path) {
                    Ok(p) => {
                        // 2026-12-28：背景视频在投影中开声（settings.bgSound 切 true）时，画面播放器不重启；
                        // 新开的音轨要与视频当前进度/暂停状态对齐，否则声音从 0 开始、和画面错位。
                        let mut bg_pos = 0i64;
                        let mut bg_paused = false;
                        if !plan.item {
                            if let Some(v) = &self.video {
                                if v.slot == VideoSlot::Bg && v.path == *path {
                                    bg_pos = v.player.position_ms().max(0);
                                    bg_paused = !v.player.is_playing();
                                }
                            }
                        }
                        p.set_loop(self.loop_on);
                        p.set_volume(self.effective_volume());
                        if bg_pos > 0 {
                            p.seek(bg_pos);
                        }
                        p.play();
                        if bg_paused {
                            p.pause();
                        }
                        self.audio = Some(ActiveAudio {
                            path: path.clone(),
                            player: p,
                        });
                    }
                    // 视频文件没有音轨很常见：记一条提示即可
                    Err(e) => log_warn(&format!("音频不可用 {path}: {e}")),
                }
            }
            changed = true;
        }
        // 同源时也把最新选项贴上（loop/volume 改了、避让状态变了）
        self.apply_loop();
        self.apply_volume();
        changed
    }

    /// UI 循环每拍调用：取最新视频帧注入槽位、收播放器事件。返回 true 表示有新帧（需重绘）。
    pub fn pump(&mut self, renderer: &mut StageRenderer) -> bool {
        let mut dirty = false;
        if let Some(v) = &self.video {
            while let Some(mut f) = v.player.take_frame() {
                // D4（2026-12-25）：换帧顺序：先把上一帧的像素 Vec 还给解码器帧池 → 新帧解码时原地复用
                // （旧实现每帧 vec![0u8; w*h*4]，1080p 30fps ≈ 250MB/s 分配）。
                // `take(&mut f.data)`：VideoFrame 带 Drop（回池），不能直接搬字段；取出后 f 里是空 Vec，Drop 不会把空壳塞回池。
                let data = std::mem::take(&mut f.data);
                if let Some(old) = renderer.take_video_frame(v.slot) {
                    v.player.recycle_buffer(old.data);
                }
                let bmp = BgraBitmap {
                    w: f.w,
                    h: f.h,
                    data,
                };
                renderer.set_video_frame(v.slot, bmp);
                dirty = true;
            }
            while let Some(ev) = v.player.poll() {
                if let MediaEvent::Error(e) = ev {
                    log_warn(&format!("视频播放错误: {e}"));
                }
            }
        }
        if let Some(a) = &self.audio {
            while let Some(ev) = a.player.poll() {
                if let MediaEvent::Error(e) = ev {
                    log_warn(&format!("音频播放错误: {e}"));
                }
            }
        }
        dirty
    }

    /// 是否正在播视频 / 音频（诊断用）。
    pub fn has_video(&self) -> bool {
        self.video.is_some()
    }

    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    pub fn video_position_ms(&self) -> Option<i64> {
        self.video.as_ref().map(|v| v.player.position_ms())
    }

    pub fn audio_position_ms(&self) -> Option<i64> {
        self.audio.as_ref().map(|a| a.player.position_ms())
    }

    // ---------- W9b-2（A1）：媒体播放条控制（节目视频/音频 + 2026-12-28 起背景视频也可控） ----------

    /// 当前视频/音频是否在播（暂停/播完 = false）。背景视频也可被播放条暂停，所以不再限定 item。
    pub fn playing(&self) -> bool {
        if let Some(v) = &self.video {
            return v.player.is_playing();
        }
        if let Some(a) = &self.audio {
            return a.player.is_playing();
        }
        false
    }

    pub fn toggle_paused(&mut self) {
        let playing = self.playing();
        self.set_paused(playing);
    }

    pub fn set_paused(&mut self, paused: bool) {
        if let Some(v) = &self.video {
            if paused {
                v.player.pause();
            } else {
                v.player.play();
            }
        }
        if let Some(a) = &self.audio {
            if paused {
                a.player.pause();
            } else {
                a.player.play();
            }
        }
    }

    pub fn seek_ms(&mut self, ms: i64) {
        let ms = ms.max(0);
        if let Some(v) = &self.video {
            v.player.seek(ms);
        }
        if let Some(a) = &self.audio {
            a.player.seek(ms);
        }
    }

    /// 6.3 mbStop：暂停并回到开头。
    pub fn stop_item(&mut self) {
        self.set_paused(true);
        self.seek_ms(0);
    }

    /// 6.3 mbVol（0..100 百分数）。
    pub fn set_volume_pct(&mut self, pct: f64) {
        self.volume = (pct / 100.0).clamp(0.0, 1.0) as f32;
        self.apply_volume();
    }

    /// 6.3 mbLoop。
    pub fn set_loop(&mut self, on: bool) {
        self.loop_on = on;
        self.apply_loop();
    }

    /// 6.3 mbDuck（智能音量避让）。
    pub fn set_smart_duck(&mut self, on: bool) {
        self.smart_duck = on;
        self.apply_volume();
    }

    /// A1：6.3 duckPanel 滑块 —— 讲话时音量降到 pct%（0–70，缺省 10）。
    pub fn set_duck_vol(&mut self, pct: f32) {
        let p = (pct / 100.0).clamp(0.0, 0.70);
        if (self.duck_vol - p).abs() > f32::EPSILON {
            self.duck_vol = p;
            self.apply_volume();
        }
    }

    /// A1：运行时避让音量百分比（0–70）。
    pub fn duck_vol_pct(&self) -> i64 {
        (self.duck_vol * 100.0).round() as i64
    }

    /// 是否需要麦克风（智能避让开着 + 正在播节目视频/音频）。
    pub fn needs_mic(&self) -> bool {
        self.item && self.smart_duck && (self.video.is_some() || self.audio.is_some())
    }

    /// display 主循环每拍喂：麦克风是否可用 + 是否在讲话。
    pub fn set_mic(&mut self, available: bool, speaking: bool) {
        let sp = available && speaking;
        if self.mic_ok != available || self.speaking != sp {
            self.mic_ok = available;
            self.speaking = sp;
            self.apply_volume();
        }
    }

    fn ducking(&self) -> bool {
        self.item && self.smart_duck && self.mic_ok && self.speaking
    }

    fn effective_volume(&self) -> f32 {
        if self.ducking() {
            self.volume.min(self.duck_vol)
        } else {
            self.volume
        }
    }

    fn apply_volume(&self) {
        if let Some(a) = &self.audio {
            // 节目音量/避让由 effective_volume 管；背景视频音轨默认 1.0，播放条拖音量后按 self.volume 生效。
            a.player.set_volume(self.effective_volume());
        }
    }

    fn apply_loop(&self) {
        let on = self.loop_on;
        if let Some(v) = &self.video {
            v.player.set_loop(on);
        }
        if let Some(a) = &self.audio {
            a.player.set_loop(on);
        }
    }

    /// 上报给 core 的节目媒体状态（display.videoState → VideoState 事件 → 界面媒体条）。
    /// `src`：当前节目项的原始媒体路径（doc.video_src / audio_src；界面拿它和当前项的 src 比对，防止切项时的旧状态串台）。
    pub fn state_json(&self, src: &str) -> Value {
        if !self.item || (self.video.is_none() && self.audio.is_none()) {
            return serde_json::json!({"src": src, "has_video": false});
        }
        let duration_ms = self
            .video
            .as_ref()
            .map(|v| v.player.duration_ms())
            .filter(|d| *d > 0)
            .or_else(|| self.audio.as_ref().map(|a| a.player.duration_ms()))
            .unwrap_or(0);
        let position_ms = self
            .video
            .as_ref()
            .map(|v| v.player.position_ms())
            .or_else(|| self.audio.as_ref().map(|a| a.player.position_ms()))
            .unwrap_or(0);
        let duck_state = if !self.smart_duck {
            "off"
        } else if !self.mic_ok {
            "nomac"
        } else if self.speaking {
            "speaking"
        } else {
            "listening"
        };
        serde_json::json!({
            "src": src,
            "has_video": true,
            "kind": self.kind,
            "paused": !self.playing(),
            "position_ms": position_ms,
            "duration_ms": duration_ms,
            "volume": (self.volume * 100.0).round() as i64,
            "loop": self.loop_on,
            "smart_duck": self.smart_duck,
            "duck_state": duck_state,
            "duck_vol": (self.duck_vol * 100.0).round() as i64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Paths {
        Paths::discover().expect("仓库根 hc.paths.json")
    }

    #[test]
    fn image_and_video_extensions() {
        assert!(is_image_path("a/b.JPG"));
        assert!(is_image_path("x.jpeg"));
        assert!(is_image_path("p.png"));
        assert!(is_image_path("w.webp"));
        assert!(is_image_path("logo.gif"));
        assert!(is_image_path("b.bmp"));
        assert!(is_image_path("双簧/1798128693803.JFIF"));
        assert!(is_image_path("x.jpe"));
        assert!(!is_image_path("assets/bg.mp4"));
        assert!(!is_image_path("D:/date/x.MP4"));
        assert!(!is_image_path("noext"));
    }

    #[test]
    fn video_item_maps_to_item_slot_with_audio() {
        let p = paths();
        if !p.assets_root.join("bg.mp4").is_file() {
            eprintln!("skip: optional local video fixture assets/bg.mp4 not present");
            return;
        }
        let mut doc = RenderDoc {
            item_type: "video".into(),
            is_video: true,
            video_src: Some("bg.mp4".into()),
            ..Default::default()
        };
        let m = page_media(&doc, &p, None);
        let (slot, path) = m.video.clone().expect("视频节目应出视频");
        assert_eq!(slot, VideoSlot::Item);
        assert!(path.ends_with("bg.mp4"), "path={path}");
        assert!(std::path::Path::new(&path).is_file());
        assert_eq!(
            m.audio.as_deref(),
            Some(path.as_str()),
            "视频节目音轨走自己的音频"
        );
        // 视频节目不看 bg，也不受 bgSound（默认静音）影响
        doc.bg = "logo.png".into();
        assert_eq!(page_media(&doc, &p, None), m);
        assert_eq!(page_media(&doc, &p, Some(&Settings::default())), m);
    }

    #[test]
    fn background_video_goes_to_bg_slot_and_is_muted_by_default() {
        let p = paths();
        if !p.assets_root.join("bg.mp4").is_file() {
            eprintln!("skip: optional local video fixture assets/bg.mp4 not present");
            return;
        }
        let mut doc = RenderDoc {
            item_type: "text".into(),
            bg: "bg.mp4".into(),
            ..Default::default()
        };
        // 旧版 2026-12-16 口径：所有背景视频默认静音（文本页也一样）
        let m = page_media(&doc, &p, None);
        let (slot, path) = m.video.clone().expect("文本页背景视频应播");
        assert_eq!(slot, VideoSlot::Bg);
        assert!(path.ends_with("bg.mp4"));
        assert!(m.audio.is_none(), "背景视频默认静音（无 settings）");
        assert!(page_media(&doc, &p, Some(&Settings::default()))
            .audio
            .is_none());

        // settings.bgSound[绝对路径小写键] = true → 出声（背景视频音频与画面同路径）
        let key = bg_path_key(&path);
        let mut on = Settings::default();
        on.bg_sound.insert(key.clone(), true);
        let m_on = page_media(&doc, &p, Some(&on));
        assert_eq!(m_on.video.clone().unwrap().0, VideoSlot::Bg);
        assert_eq!(
            m_on.audio.as_deref(),
            Some(path.as_str()),
            "bgSound 开启应出声"
        );
        // 歌曲页（poem）同样只看 bgSound，不再写死静音
        doc.item_type = "poem".into();
        assert!(page_media(&doc, &p, Some(&on)).audio.is_some());
        assert!(page_media(&doc, &p, Some(&Settings::default()))
            .audio
            .is_none());
        // bgSound 值写成 false 不算开启（旧版 === true 严格判断）
        let mut off = Settings::default();
        off.bg_sound.insert(key, false);
        assert!(page_media(&doc, &p, Some(&off)).audio.is_none());

        // 图片背景：不当视频
        doc.item_type = "text".into();
        doc.bg = "logo.png".into();
        assert_eq!(page_media(&doc, &p, None), PageMedia::default());
        // 不存在 / 空背景：没有媒体
        doc.bg = "assets/not-exist.mp4".into();
        assert_eq!(page_media(&doc, &p, None), PageMedia::default());
        doc.bg = "  ".into();
        assert_eq!(page_media(&doc, &p, None), PageMedia::default());
    }

    #[test]
    fn bg_sound_keys_follow_old_bg_path_key_rules() {
        // 旧版 bgPathKey：file:/// 去前缀并解码、反斜杠转 /、小写
        assert_eq!(bg_path_key("D:\\date\\x.mp4"), "d:/date/x.mp4");
        assert_eq!(bg_path_key("D:/date/x.MP4"), "d:/date/x.mp4");
        assert_eq!(bg_path_key("file:///D:/date/x.mp4"), "d:/date/x.mp4");
        assert_eq!(
            bg_path_key("file:///D:/date/My%20Video.mp4"),
            "d:/date/my video.mp4"
        );
        assert_eq!(bg_path_key("  C:\\A B\\c.mp4  "), "c:/a b/c.mp4");
        assert_eq!(bg_path_key(""), "");

        // data/settings.json 真实键形态：d:/date/imports/.../1796647557242.mp4
        let legacy_key = "d:/date/imports/1792917497934/1796647557242.mp4";
        let mut s = Settings::default();
        s.bg_sound.insert(legacy_key.into(), true);
        let abs = Path::new("D:\\date\\imports\\1792917497934\\1796647557242.mp4");
        assert!(
            bg_sound_enabled(Some(&s), abs, legacy_key),
            "盘符大小写/斜杠归一后命中"
        );
        assert!(!bg_sound_enabled(
            Some(&s),
            Path::new("D:\\date\\imports\\1792917497934\\other.mp4"),
            "other.mp4"
        ));
        assert!(!bg_sound_enabled(None, abs, legacy_key));
        // 原始 src 是相对名、但 settings 按相对名记的情况也能命中
        let mut rel = Settings::default();
        rel.bg_sound.insert("bg.mp4".into(), true);
        assert!(bg_sound_enabled(
            Some(&rel),
            Path::new("C:\\proj\\assets\\bg.mp4"),
            "bg.mp4"
        ));
    }

    #[test]
    fn per_page_background_video_switches_via_page_bgs() {
        use serde_json::json;
        let p = paths();
        if !p.assets_root.join("bg.mp4").is_file() || !p.assets_root.join("bg2.mp4").is_file() {
            eprintln!("skip: optional local video fixtures assets/bg.mp4, bg2.mp4 not present");
            return;
        }
        // 文本 2 页：pageBgs[0] 为空 → 回退 item.bg（bg.mp4）；pageBgs[1] 指定 bg2.mp4
        let plan: hc_model::Plan = serde_json::from_value(json!({
            "version": 2,
            "name": "背景切换测试",
            "items": [{
                "type": "text", "name": "两页文本",
                "lines": ["第一页文字", "第二页文字"],
                "bg": "bg.mp4",
                "pageBgs": ["", "bg2.mp4"]
            }]
        }))
        .unwrap();
        let d0 = hc_stage::build_doc(&plan, 0, 0, 0);
        let d1 = hc_stage::build_doc(&plan, 0, 1, 0);
        let m0 = page_media(&d0, &p, None);
        assert_eq!(m0.video.as_ref().unwrap().0, VideoSlot::Bg);
        assert!(
            m0.video.as_ref().unwrap().1.ends_with("bg.mp4"),
            "{:?}",
            m0.video
        );
        let m1 = page_media(&d1, &p, None);
        assert_eq!(m1.video.as_ref().unwrap().0, VideoSlot::Bg);
        assert!(
            m1.video.as_ref().unwrap().1.ends_with("bg2.mp4"),
            "{:?}",
            m1.video
        );

        // 第 0 页用图片背景（pageBgs 覆盖 bg）→ 无视频（调用方 sync 会停掉上一页的播放器）
        let plan2: hc_model::Plan = serde_json::from_value(json!({
            "name": "图片页",
            "items": [{
                "type": "text", "name": "两页",
                "lines": ["一", "二"],
                "bg": "bg.mp4",
                "pageBgs": ["logo.png", ""]
            }]
        }))
        .unwrap();
        let e0 = hc_stage::build_doc(&plan2, 0, 0, 0);
        assert_eq!(
            page_media(&e0, &p, None),
            PageMedia::default(),
            "图片背景不出视频"
        );
        let e1 = hc_stage::build_doc(&plan2, 0, 1, 0);
        assert!(page_media(&e1, &p, None)
            .video
            .as_ref()
            .unwrap()
            .1
            .ends_with("bg.mp4"));

        // item.bg 也空 + pageBgs 空串 → 该页没有背景视频（停掉上一个）
        let plan3: hc_model::Plan = serde_json::from_value(json!({
            "name": "无背景",
            "items": [{
                "type": "text", "name": "两页",
                "lines": ["一", "二"],
                "bg": "",
                "pageBgs": ["", "bg.mp4"]
            }]
        }))
        .unwrap();
        let f0 = hc_stage::build_doc(&plan3, 0, 0, 0);
        assert_eq!(page_media(&f0, &p, None), PageMedia::default());
        let f1 = hc_stage::build_doc(&plan3, 0, 1, 0);
        assert!(page_media(&f1, &p, None).video.is_some());
    }

    #[test]
    fn audio_item_plays_audio_only_and_missing_files_are_ignored() {
        let p = paths();
        if !p.assets_root.join("bg.mp4").is_file() {
            eprintln!("skip: optional local video fixture assets/bg.mp4 not present");
            return;
        }
        // 绝对路径的音频文件（用 assets/bg.mp4 代替存在性；只验分类，不验解码）
        let abs = p.assets_root.join("bg.mp4").to_string_lossy().to_string();
        let doc = RenderDoc {
            item_type: "audio".into(),
            is_audio: true,
            audio_src: Some(abs.clone()),
            bg: "bg.mp4".into(), // 音频节目不播背景视频
            ..Default::default()
        };
        let m = page_media(&doc, &p, None);
        assert!(m.video.is_none(), "音频节目画面不动");
        assert_eq!(m.audio.as_deref(), Some(abs.as_str()));
        // 音频节目 src 丢文件 → 无媒体
        let doc2 = RenderDoc {
            item_type: "audio".into(),
            is_audio: true,
            audio_src: Some("D:/date/imports/1792917497934/missing.mp3".into()),
            ..Default::default()
        };
        assert_eq!(page_media(&doc2, &p, None), PageMedia::default());
        // 普通文字页无背景 → 无媒体
        let doc3 = RenderDoc {
            item_type: "text".into(),
            ..Default::default()
        };
        assert_eq!(page_media(&doc3, &p, None), PageMedia::default());
    }

    /// W9b-2（A1）：节目视频的 loop/volume/smartDuck（6.3 item 字段）→ PageMedia；背景视频不算 item 恒循环。
    #[test]
    fn video_item_media_opts_flow_into_page_media() {
        let p = paths();
        if !p.assets_root.join("bg.mp4").is_file() {
            eprintln!("skip: optional local video fixture assets/bg.mp4 not present");
            return;
        }
        let doc = RenderDoc {
            item_type: "video".into(),
            is_video: true,
            video_src: Some("bg.mp4".into()),
            media_loop: true,
            media_volume: Some(55.0),
            media_smart_duck: true,
            ..Default::default()
        };
        let m = page_media(&doc, &p, None);
        assert!(m.item && m.loop_on && m.smart_duck);
        assert!((m.volume - 0.55f32).abs() < 1e-4);
        // 缺省（项上没有 loop/volume/smartDuck）：不循环、80%、不避让（6.3 口径）
        let d2 = RenderDoc {
            item_type: "video".into(),
            is_video: true,
            video_src: Some("bg.mp4".into()),
            ..Default::default()
        };
        let m2 = page_media(&d2, &p, None);
        assert!(m2.item && !m2.loop_on && !m2.smart_duck);
        assert!((m2.volume - 0.8f32).abs() < 1e-4);
        // 背景视频：不是节目（媒体条不管它），恒循环、音量 1.0
        let d3 = RenderDoc {
            item_type: "text".into(),
            bg: "bg.mp4".into(),
            ..Default::default()
        };
        let m3 = page_media(&d3, &p, None);
        assert!(!m3.item && m3.loop_on && !m3.smart_duck);
        assert!((m3.volume - 1.0).abs() < 1e-6);
    }

    /// 2026-12-28：背景视频（item=false）也接受媒体条控制；状态上报仍不把它当节目视频（has_video=false）。
    #[test]
    fn background_video_accepts_playback_controls_without_item_flag() {
        let mut e = MediaEngine::new();
        e.item = false;
        assert!(!e.playing());
        // 以前 set_paused/seek/stop/volume/loop 开头都有 if !self.item { return; }，背景视频点了没反应。
        e.set_paused(true);
        e.seek_ms(1200);
        e.stop_item();
        e.set_loop(false);
        assert!(!e.loop_on);
        e.set_volume_pct(35.0);
        assert!((e.volume - 0.35).abs() < 1e-6);
        // 背景视频仍不走节目视频状态/麦克风避让，媒体条靠预览 <video> 操作（避免顶掉当前项的视频状态）。
        assert!(!e.needs_mic());
        assert_eq!(e.state_json("bg.mp4")["has_video"], false);
    }

    /// A1：duckPanel 调避让音量（0–70%）：speaking 时 effective_volume = min(volume, duck_vol)，state_json 带 duck_vol。
    #[test]
    fn duck_vol_defaults_to_10pct_and_follows_set_duck_vol() {
        let mut e = MediaEngine::new();
        e.item = true;
        e.smart_duck = true;
        e.mic_ok = true;
        e.speaking = true;
        e.volume = 0.8;
        assert!((e.effective_volume() - 0.10).abs() < 1e-6, "默认避让到 10%");
        assert_eq!(e.duck_vol_pct(), 10);
        assert_eq!(e.state_json("x.mp4")["src"], "x.mp4");
        e.set_duck_vol(30.0);
        assert!((e.effective_volume() - 0.30).abs() < 1e-6);
        assert_eq!(e.duck_vol_pct(), 30);
        // 超界钳到 0..=70
        e.set_duck_vol(99.0);
        assert_eq!(e.duck_vol_pct(), 70);
        e.set_duck_vol(-5.0);
        assert_eq!(e.duck_vol_pct(), 0);
        // 不讲话时恢复原音量
        e.speaking = false;
        assert!((e.effective_volume() - 0.8).abs() < 1e-6);
    }
}
