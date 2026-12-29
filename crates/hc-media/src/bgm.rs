//! `BgmPlayer` 背景音乐播放器 + 音量闪避（P6-3）。
//!
//! 语义照旧版 `renderer/console/10-media-notice-p1/p2.js`（`12-skin-playback-p1.js` 是音量滑块接线）：
//! - 基准音量 `bgmVolumePref` 默认 0.8（80%），界面滑块 0~100 → 0.0~1.0；
//! - `settings.duckLevel`（默认 70，单位 %）：话筒讲话时 BGM 有效音量**降到**
//!   `min(基准音量, duckLevel/100)` —— 旧代码
//!   `setBgmVolumeSmooth(speaking ? Math.min(bgmVolumePref, VD_DUCK_VOL) : bgmVolumePref, …)`；
//! - 智能模式三选一（旧 `setMusicSmartMode('none'|'duck'|'pause')`）：
//!   - `None`：不理会讲话；
//!   - `Duck`（旧 `bgmSmartDuck`）：讲话时压低音量，讲完恢复基准音量；
//!   - `Pause`（旧 `bgmSmartPause`）：讲话时自动暂停（记 `hold`，只恢复它自己暂停的），讲完继续；
//! - 播放列表来自 `plan.musicList`（`{order,title,src}`）；一首播完停住（旧 `onended` 不自动下一首），
//!   再点播放从头重播；点列表同一首 = 从头重播（旧 `playBgmAt` → `startBgm` 新建 `Audio`）。
//!
//! 首版说明：闪避音量瞬切（旧版有 260ms/1100ms 的补间），接口与计算口径与旧版一致。

use crate::{AudioPlayer, MediaEvent};
use hc_base::err::{HcError, Result};

/// 旧版 `HC.player.state.bgmVolumePref` 默认 0.8。
pub const DEFAULT_VOLUME: f32 = 0.8;
/// `settings.duckLevel` 默认 70（讲话时降到 70%）。
pub const DEFAULT_DUCK_LEVEL_PCT: f32 = 70.0;

fn clamp_volume(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn clamp_duck_level(pct: f32) -> f32 {
    if pct.is_finite() {
        pct.clamp(0.0, 100.0)
    } else {
        DEFAULT_DUCK_LEVEL_PCT
    }
}

/// 闪避后的有效音量（纯函数，照旧版 `applyBgmSpeech`：`Math.min(bgmVolumePref, VD_DUCK_VOL)`）。
/// `duck_level_pct` 是 `settings.duckLevel`（百分比 0~100）；仅 `speaking && smart_duck` 时压低。
pub fn ducked_volume(pref: f32, duck_level_pct: f32, smart_duck: bool, speaking: bool) -> f32 {
    let pref = clamp_volume(pref);
    if speaking && smart_duck {
        pref.min(clamp_duck_level(duck_level_pct) / 100.0)
    } else {
        pref
    }
}

/// 智能模式（旧 `bgmSmartDuck` / `bgmSmartPause` 两开关合起来的三态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BgmSmartMode {
    #[default]
    None,
    /// 旧 `bgmSmartDuck`：讲话时压低 BGM（`duckLevel`），讲完恢复。
    Duck,
    /// 旧 `bgmSmartPause`：讲话时自动暂停 BGM，讲完恢复。
    Pause,
}

/// 播放列表一首歌（`plan.musicList` 项 `{order,title,src}`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BgmTrack {
    pub title: String,
    /// 已解析成本机可用路径的媒体地址（旧 `D:/date/...` 由调用方先 `normalize_media_path`）。
    pub src: String,
}

impl BgmTrack {
    /// 从 `plan.musicList` 的 JSON 项解析；缺 `src` 的项返回 None。
    pub fn from_value(v: &serde_json::Value) -> Option<BgmTrack> {
        let src = v
            .get("src")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if src.is_empty() {
            return None;
        }
        let title = v
            .get("title")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        Some(BgmTrack { title, src })
    }

    /// 解析整个 `musicList` 数组（保持原顺序）。
    pub fn list_from_values(values: &[serde_json::Value]) -> Vec<BgmTrack> {
        values.iter().filter_map(BgmTrack::from_value).collect()
    }
}

/// 状态快照（`hc-media-svc` 的 `MediaState` 用）。
#[derive(Debug, Clone, PartialEq)]
pub struct BgmState {
    pub index: i32,
    pub title: String,
    pub playing: bool,
    pub ducked: bool,
    pub position_ms: i64,
    pub duration_ms: i64,
    /// 基准音量（旧 `bgmVolumePref`）
    pub volume: f32,
    /// 实际写进播放器的音量（闪避/智能暂停后的值）
    pub effective_volume: f32,
    /// 是否循环播放
    pub looping: bool,
}

/// 背景音乐播放器：播放列表 + AudioPlayer + 音量闪避/智能暂停状态机（P6-3）。
pub struct BgmPlayer {
    tracks: Vec<BgmTrack>,
    index: i32,
    player: Option<AudioPlayer>,
    pref_volume: f32,
    duck_level_pct: f32,
    mode: BgmSmartMode,
    /// 话筒讲话中（旧 `vdMicSpeaking`）
    speaking: bool,
    /// 因讲话被智能暂停挂起（旧 `bgmSmartPauseHold`）
    hold: bool,
    /// 循环播放（旧 BGM 无自动下一首；P6-4 供 `bgm.loop` / 媒体进程恢复用）
    loop_play: bool,
    /// 音量补间：当前值 = vol_from + (vol_to-vol_from)*elapsed/duration
    /// （旧版讲话压低 260ms、讲完恢复 1100ms，`setBgmVolumeSmooth`）
    vol_from: f32,
    vol_to: f32,
    vol_elapsed_ms: u64,
    vol_dur_ms: u64,
}

impl Default for BgmPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl BgmPlayer {
    pub fn new() -> BgmPlayer {
        BgmPlayer {
            tracks: Vec::new(),
            index: -1,
            player: None,
            pref_volume: DEFAULT_VOLUME,
            duck_level_pct: DEFAULT_DUCK_LEVEL_PCT,
            mode: BgmSmartMode::None,
            speaking: false,
            hold: false,
            loop_play: false,
            vol_from: DEFAULT_VOLUME,
            vol_to: DEFAULT_VOLUME,
            vol_elapsed_ms: 0,
            vol_dur_ms: 0,
        }
    }

    pub fn tracks(&self) -> &[BgmTrack] {
        &self.tracks
    }

    pub fn index(&self) -> i32 {
        self.index
    }

    pub fn current_track(&self) -> Option<&BgmTrack> {
        if self.index >= 0 {
            self.tracks.get(self.index as usize)
        } else {
            None
        }
    }

    /// 换播放列表（来自 `plan.musicList`）：当前曲还在原位就没收没变、继续播；
    /// 否则停掉当前曲并回到未选曲（index = -1）。
    pub fn set_playlist(&mut self, tracks: Vec<BgmTrack>) {
        let i = self.index as usize;
        let keep = self.index >= 0
            && self.player.is_some()
            && self.tracks.get(i).map(|t| t.src.as_str()) == tracks.get(i).map(|t| t.src.as_str());
        self.tracks = tracks;
        if !keep {
            self.player = None;
            self.index = -1;
            self.hold = false;
            self.snap_volume();
        }
    }

    /// 基准音量 + 闪避模式决定的目标音量（不含补间中间值）。
    fn target_effective(&self) -> f32 {
        ducked_volume(
            self.pref_volume,
            self.duck_level_pct,
            self.mode == BgmSmartMode::Duck,
            self.speaking,
        )
    }

    /// 当前该写进播放器的音量（基准音量 + 闪避补间中的瞬时值）。
    fn current_effective(&self) -> f32 {
        if self.vol_dur_ms == 0 {
            return clamp_volume(self.vol_to);
        }
        let t = (self.vol_elapsed_ms as f32 / self.vol_dur_ms as f32).clamp(0.0, 1.0);
        clamp_volume(self.vol_from + (self.vol_to - self.vol_from) * t)
    }

    fn push_volume(&self) {
        if let Some(p) = &self.player {
            p.set_volume(self.current_effective());
        }
    }

    /// 立即落到目标音量（切模式 / 改基准音量 / 改 duckLevel / 开播时用）。
    fn snap_volume(&mut self) {
        let target = self.target_effective();
        self.vol_from = target;
        self.vol_to = target;
        self.vol_elapsed_ms = 0;
        self.vol_dur_ms = 0;
        self.push_volume();
    }

    /// 开始一段音量补间：讲话压低 260ms、讲完恢复 1100ms（旧 `setBgmVolumeSmooth`）。
    fn tween_volume_to(&mut self, target: f32, duration_ms: u64) {
        let cur = self.current_effective();
        self.vol_from = cur;
        self.vol_to = clamp_volume(target);
        self.vol_elapsed_ms = 0;
        self.vol_dur_ms = duration_ms.max(1);
        self.push_volume();
    }

    /// 由媒体进程每 100ms 调用，推进音量补间并写进播放器。
    pub fn tick(&mut self, dt_ms: u64) {
        if self.vol_dur_ms == 0 {
            return;
        }
        self.vol_elapsed_ms = (self.vol_elapsed_ms + dt_ms).min(self.vol_dur_ms);
        self.push_volume();
        if self.vol_elapsed_ms >= self.vol_dur_ms {
            let end = self.vol_to;
            self.vol_from = end;
            self.vol_to = end;
            self.vol_elapsed_ms = 0;
            self.vol_dur_ms = 0;
        }
    }

    /// 按当前模式与讲话状态落实动作：
    /// Duck 讲话压低 260ms / 讲完恢复 1100ms；
    /// Pause 检测到讲话立即暂停并保持停止（不自动续播，用户点播放才恢复，按 2026-12-28 用户要求）；
    /// `animate=false` 时立即落位。
    fn apply_speech(&mut self, animate: bool) {
        if self.mode == BgmSmartMode::Duck {
            let target = self.target_effective();
            if animate {
                let ms = if self.speaking { 260 } else { 1100 };
                self.tween_volume_to(target, ms);
            } else {
                self.snap_volume();
            }
            return;
        }
        self.snap_volume();
        if self.mode != BgmSmartMode::Pause {
            return;
        }
        if self.speaking {
            if let Some(p) = &self.player {
                if p.is_playing() && !self.hold {
                    self.hold = true;
                    p.pause();
                }
            }
        }
        // 讲话结束不自动 play：智能暂停是「发现说话直接停止播放」，由用户点播放恢复。
    }

    /// 播放第 `i` 首（旧 `playBgmAt(i)`）：换曲 = 打开新播放器从 0 播；同一首 = 从头重播。
    pub fn play_index(&mut self, i: usize) -> Result<()> {
        let track = self
            .tracks
            .get(i)
            .cloned()
            .ok_or_else(|| HcError::Invalid(format!("播放列表没有第 {} 首", i + 1)))?;
        if self.player.is_some() && self.index == i as i32 {
            self.hold = false;
            if let Some(p) = &self.player {
                p.seek(0);
                p.play();
            }
            self.push_volume();
            return Ok(());
        }
        self.player = None; // 停掉上一首（Drop = stop + join）
        self.hold = false;
        let p = AudioPlayer::open_source(&track.src)?;
        p.set_loop(self.loop_play);
        p.set_volume(self.current_effective());
        p.play();
        self.player = Some(p);
        self.index = i as i32;
        self.apply_speech(false); // 讲话中开播且模式为 Pause → 立即挂起；Duck 按当前讲话状态落位
        Ok(())
    }

    /// 播放/继续（旧底栏音乐条点播放：先清智能暂停挂起再播）。
    pub fn play(&mut self) -> Result<()> {
        if self.player.is_none() {
            if self.tracks.is_empty() {
                return Err(HcError::Invalid("播放列表为空".into()));
            }
            let i = if self.index >= 0 && (self.index as usize) < self.tracks.len() {
                self.index as usize
            } else {
                0
            };
            return self.play_index(i);
        }
        self.hold = false;
        if let Some(p) = &self.player {
            p.play(); // 播完后 AudioPlayer 会从头重播
        }
        self.push_volume();
        Ok(())
    }

    /// 暂停（手动；清挂起标记）。
    pub fn pause(&mut self) {
        self.hold = false;
        if let Some(p) = &self.player {
            p.pause();
        }
    }

    /// 停止并回到开头（旧 stop：`pause()` + `currentTime = 0`，播放器保留）。
    pub fn stop(&mut self) {
        self.hold = false;
        if let Some(p) = &self.player {
            p.pause();
            p.seek(0);
        }
    }

    pub fn seek(&self, ms: i64) {
        if let Some(p) = &self.player {
            p.seek(ms);
        }
    }

    pub fn position_ms(&self) -> i64 {
        self.player.as_ref().map(|p| p.position_ms()).unwrap_or(0)
    }

    pub fn duration_ms(&self) -> i64 {
        self.player.as_ref().map(|p| p.duration_ms()).unwrap_or(0)
    }

    pub fn is_playing(&self) -> bool {
        self.player
            .as_ref()
            .map(|p| p.is_playing())
            .unwrap_or(false)
    }

    /// 是否处于闪避状态（开了 Duck、讲话中，且有效音量确实低于基准）。
    pub fn ducked(&self) -> bool {
        self.mode == BgmSmartMode::Duck
            && self.speaking
            && self.target_effective() + 1e-6 < self.pref_volume
    }

    /// 是否正被智能暂停挂着（音乐停在 hold 状态，等讲话结束自动恢复）。
    pub fn holding(&self) -> bool {
        self.hold
    }

    /// 基准音量 0.0~1.0（旧 `bgmVolumePref`，界面滑块 0~100）。
    pub fn set_volume(&mut self, v: f32) {
        self.pref_volume = clamp_volume(v);
        self.snap_volume();
    }

    pub fn volume(&self) -> f32 {
        self.pref_volume
    }

    /// `settings.duckLevel`（百分比 0~100，默认 70；旧界面滑块上限 70）。
    pub fn set_duck_level(&mut self, pct: f32) {
        self.duck_level_pct = clamp_duck_level(pct);
        self.snap_volume();
    }

    pub fn duck_level(&self) -> f32 {
        self.duck_level_pct
    }

    /// 实际写进播放器的音量（基准 + 闪避后的值）。
    pub fn effective_volume(&self) -> f32 {
        self.current_effective()
    }

    pub fn smart_mode(&self) -> BgmSmartMode {
        self.mode
    }

    /// 切换智能模式：只清掉挂起标记（不自动续播已因讲话停止的音乐），音量按新模式归位，
    /// 再按当前讲话状态立即生效。
    pub fn set_smart_mode(&mut self, mode: BgmSmartMode) {
        self.hold = false;
        self.mode = mode;
        self.apply_speech(false);
    }

    /// 话筒讲话状态变化（旧 `applyBgmSpeech(speaking)`；由媒体进程/麦克风检测调用）。
    pub fn set_speaking(&mut self, speaking: bool) {
        if self.speaking == speaking {
            return;
        }
        self.speaking = speaking;
        self.apply_speech(true);
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    /// 循环播放开关（换曲后仍生效；`MediaCmd` 的 `bgm.loop`）。
    pub fn set_loop(&mut self, on: bool) {
        self.loop_play = on;
        if let Some(p) = &self.player {
            p.set_loop(on);
        }
    }

    pub fn looping(&self) -> bool {
        self.loop_play
    }

    /// 取一条播放器事件（FirstFrame/Ended/Error）；播完自动清掉智能暂停挂起（旧 `onended`）。
    pub fn poll(&mut self) -> Option<MediaEvent> {
        let ev = self.player.as_ref()?.poll()?;
        if matches!(ev, MediaEvent::Ended) {
            self.hold = false;
        }
        Some(ev)
    }

    /// 状态快照（`hc-media-svc` 的 `MediaState`）。
    pub fn state(&self) -> BgmState {
        let (playing, position_ms, duration_ms) = match &self.player {
            Some(p) => (p.is_playing(), p.position_ms(), p.duration_ms()),
            None => (false, 0, 0),
        };
        BgmState {
            index: self.index,
            title: self
                .current_track()
                .map(|t| t.title.clone())
                .unwrap_or_default(),
            playing,
            ducked: self.ducked(),
            position_ms,
            duration_ms,
            volume: self.pref_volume,
            effective_volume: self.current_effective(),
            looping: self.loop_play,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn duck_volume_follows_old_apply_speech_math() {
        // 基准 0.8、duckLevel 70（默认）：不讲话 0.8；讲话且开 Duck → min(0.8, 0.70)=0.70
        assert!((ducked_volume(0.8, 70.0, true, false) - 0.8).abs() < 1e-6);
        assert!((ducked_volume(0.8, 70.0, true, true) - 0.70).abs() < 1e-6);
        // 基准音量比闪避档还低：取 min → 不放大
        assert!((ducked_volume(0.5, 70.0, true, true) - 0.5).abs() < 1e-6);
        // 旧默认档 10%：讲话时降到 0.10
        assert!((ducked_volume(0.8, 10.0, true, true) - 0.10).abs() < 1e-6);
        // 没开 Duck：讲话也不动
        assert!((ducked_volume(0.8, 70.0, false, true) - 0.8).abs() < 1e-6);
        // 边界：duckLevel 0 → 静音；100 → 等于 min(pref,1)=pref（等于没闪）
        assert_eq!(ducked_volume(0.8, 0.0, true, true), 0.0);
        assert!((ducked_volume(0.8, 100.0, true, true) - 0.8).abs() < 1e-6);
        // 越界/非法值被夹住
        assert!((ducked_volume(1.5, 150.0, true, true) - 1.0).abs() < 1e-6);
        assert_eq!(ducked_volume(-1.0, 70.0, false, false), 0.0);
        assert_eq!(ducked_volume(f32::NAN, 70.0, false, false), 0.0);
    }

    #[test]
    fn defaults_and_volume_clamping() {
        let mut b = BgmPlayer::new();
        assert_eq!(b.volume(), DEFAULT_VOLUME);
        assert_eq!(b.volume(), 0.8);
        assert_eq!(b.duck_level(), DEFAULT_DUCK_LEVEL_PCT);
        assert_eq!(b.duck_level(), 70.0);
        assert_eq!(b.index(), -1);
        assert_eq!(b.smart_mode(), BgmSmartMode::None);
        assert!(!b.is_playing());
        assert!(!b.looping());
        b.set_loop(true);
        assert!(b.looping());
        assert!(b.state().looping);
        b.set_loop(false);
        assert!(!b.looping());
        b.set_volume(2.0);
        assert_eq!(b.volume(), 1.0);
        b.set_volume(-0.5);
        assert_eq!(b.volume(), 0.0);
        b.set_duck_level(300.0);
        assert_eq!(b.duck_level(), 100.0);
        b.set_duck_level(f32::NAN);
        assert_eq!(b.duck_level(), DEFAULT_DUCK_LEVEL_PCT);
        // 没开播放器时状态快照也安全
        let st = b.state();
        assert_eq!(st.index, -1);
        assert!(!st.playing && !st.ducked);
        assert_eq!(st.position_ms, 0);
    }

    #[test]
    fn smart_mode_and_speaking_drive_effective_volume_without_device() {
        let mut b = BgmPlayer::new();
        // 默认 none：讲话不影响音量
        b.set_speaking(true);
        assert_eq!(b.effective_volume(), 0.8);
        assert!(!b.ducked());
        // 切 Duck：立即降到 0.7
        b.set_smart_mode(BgmSmartMode::Duck);
        assert!((b.effective_volume() - 0.7).abs() < 1e-6);
        assert!(b.ducked());
        // 改 duckLevel 立即生效
        b.set_duck_level(30.0);
        assert!((b.effective_volume() - 0.3).abs() < 1e-6);
        // 讲话结束 → 1100ms 渐强恢复基准音量
        b.set_speaking(false);
        assert!(
            (b.effective_volume() - 0.3).abs() < 1e-6,
            "补间从当前值起步"
        );
        b.tick(550);
        assert!(b.effective_volume() > 0.3 && b.effective_volume() < 0.8);
        b.tick(550);
        assert!((b.effective_volume() - 0.8).abs() < 1e-6);
        assert!(!b.ducked());
        // duckLevel 高于基准音量时不算闪避（声音没变）
        b.set_duck_level(90.0);
        b.set_speaking(true);
        assert!((b.effective_volume() - 0.8).abs() < 1e-6);
        assert!(!b.ducked(), "有效音量未低于基准时不该标 ducked");
        // 切回 None → 恢复基准
        b.set_smart_mode(BgmSmartMode::None);
        assert_eq!(b.effective_volume(), 0.8);
        // Pause 模式不改音量
        b.set_smart_mode(BgmSmartMode::Pause);
        assert_eq!(b.effective_volume(), 0.8);
        assert!(!b.ducked());
    }

    #[test]
    fn duck_uses_260ms_down_and_1100ms_up_tween() {
        let mut b = BgmPlayer::new();
        b.set_duck_level(30.0);
        b.set_smart_mode(BgmSmartMode::Duck);
        assert!((b.effective_volume() - 0.8).abs() < 1e-6);
        b.set_speaking(true);
        // 起始仍是 0.8，130ms 到一半，260ms 落到 0.3
        assert!((b.effective_volume() - 0.8).abs() < 1e-6);
        b.tick(130);
        assert!((b.effective_volume() - 0.55).abs() < 0.02);
        b.tick(130);
        assert!((b.effective_volume() - 0.3).abs() < 1e-6);
        // 讲完 1100ms 渐强：550ms 一半，1100ms 回 0.8
        b.set_speaking(false);
        b.tick(550);
        assert!((b.effective_volume() - 0.55).abs() < 0.02);
        b.tick(550);
        assert!((b.effective_volume() - 0.8).abs() < 1e-6);
        // 切模式立即落位，不留补间尾巴
        b.set_speaking(true);
        b.tick(100);
        b.set_smart_mode(BgmSmartMode::None);
        assert!((b.effective_volume() - 0.8).abs() < 1e-6);
    }

    #[test]
    fn smart_pause_holds_stopped_after_speech_ends() {
        // 智能暂停：检测到讲话后停止播放并保持停止，停话后不自动续播，等用户手动播放/停止完成。
        let mut b = BgmPlayer::new();
        b.set_smart_mode(BgmSmartMode::Pause);
        b.hold = true; // 模拟已经因讲话暂停
        b.set_speaking(true);
        assert!(b.holding(), "讲话中保持挂起");
        b.set_speaking(false);
        assert!(b.holding(), "停话后不自动恢复播放");
        b.stop();
        assert!(!b.holding(), "手动停止清挂起");
        b.hold = true;
        b.set_smart_mode(BgmSmartMode::None);
        assert!(!b.holding(), "切换智能模式清挂起");
    }

    #[test]
    fn track_parsing_and_playlist_keep_rules() {
        let v = json!({"order": 0, "title": "普世欢腾", "src": "D:/date/imports/a.mp3"});
        let t = BgmTrack::from_value(&v).unwrap();
        assert_eq!(t.title, "普世欢腾");
        assert_eq!(t.src, "D:/date/imports/a.mp3");
        assert!(BgmTrack::from_value(&json!({"title": "无 src"})).is_none());
        assert!(BgmTrack::from_value(&json!({"title": "空", "src": "  "})).is_none());
        let list = BgmTrack::list_from_values(&[
            json!({"title": "一", "src": "a.mp3"}),
            json!({"title": "坏的"}),
            json!({"title": "二", "src": "b.mp3"}),
        ]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].src, "b.mp3");

        // 无播放器时 set_playlist 只换列表，不改 index
        let mut b = BgmPlayer::new();
        b.set_playlist(list.clone());
        assert_eq!(b.tracks().len(), 2);
        assert_eq!(b.index(), -1);
        assert!(b.current_track().is_none());
        assert!(b.play_index(5).is_err(), "越界索引应报错");
        assert!(b.play().is_err(), "空/无文件列表 play 应报错");
    }
}
