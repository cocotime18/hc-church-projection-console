//! 麦克风讲话检测（旧版 `micLoop` 的 Rust/WinMM 等价实现）。
//!
//! 用 `waveInOpen(WAVE_MAPPER, 16kHz/mono/16bit)` 持续录音，每 ~100ms 算一帧 RMS。
//! 界面状态机/保持时长照 6.3（讲话开始 120ms、结束 650ms；强讲话触发后停话 900ms 恢复），
//! 但 6.3 跑在 Electron getUserMedia 上，本机 WebView2 禁止 getUserMedia，只能用 WinMM 原始 PCM；
//! 本机麦增益偏低（正常讲话 RMS 0.04~0.06），所以阈值按实测重标定：
//! - 普通讲话：threshold = max(0.030, min(0.09, noise*1.4+0.012))，持续 ≥200ms 判开始，静音 ≥650ms 判结束；
//! - 强讲话（智能暂停）：strong 阈值同上，用“分数累积”容忍音节间停顿（每帧超过阈值 +1，低于阈值 ×0.8，
//!   累计 ≥2.0 即判讲话中，停话 ≥900ms 恢复），说话即停、普通音量讲话也能立即触发。
//! - 每帧都更新噪声基线（rms <= 阈值时 noise = max(0.005, noise*0.85 + rms*0.15)）。
//!
//! 没有可用麦克风时 `MicDetector::start()` 返回 None（不报错、不影响播放）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::PSTR;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset,
    waveInStart, waveInUnprepareHeader, IMMDeviceEnumerator, MMDeviceEnumerator, CALLBACK_NULL,
    HWAVEIN, WAVEFORMATEX, WAVEHDR, WAVE_FORMAT_PCM, WAVE_MAPPER, WHDR_DONE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};

/// 2026-12-28：很多机器上麦克风设备是“已启用/隐私允许”，但系统输入音量是 0 或静音（Teams 等软件或误触）。
/// 此时 waveInOpen 照样成功、读到的全是 ~0.0002 底噪，界面却显示「监听中」，智能暂停/避让永远不触发。
/// 开麦前检查默认录音端点：静音或音量 < 5% 时自动解静音并拉到 80%（只修明显不可用的输入音量）。
/// 是否属于“明显不可用”的输入音量（静音或低于 5%），需要自动解静音并拉高。
fn should_heal_input(muted: bool, level: f32) -> bool {
    muted || level < 0.05
}

/// 普通讲话阈值（智能音量避让）。本机 WinMM 麦增益低（安静 0.006~0.015、讲话 0.04~0.06、
/// 外放音乐串音 0.014~0.029），沿用 6.3 公式（noise*2.2+0.012）时会被噪声基线抬到 0.05 以上。
fn speech_threshold(noise: f32) -> f32 {
    (noise * 1.4 + 0.012).clamp(0.030, 0.09)
}

/// 强讲话阈值（智能暂停）。本机实测：外放音乐串音峰值 0.0286、正常讲话 0.04~0.06；
/// 阈值夹在 0.030 以上避开音乐串音，普通音量说话一开口就触发暂停。
fn strong_threshold(noise: f32) -> f32 {
    (noise * 1.4 + 0.012).clamp(0.030, 0.09)
}

/// 强讲话累积器：说话有音节停顿，不能要求每帧都连续过线。超过阈值 +1 分，低于阈值 ×0.8 衰减，
/// 累计 ≥2.0 触发（连续两帧 200ms 即停，或有间隔的短句也会快速累积）。
struct StrongAccumulator {
    score: f32,
    active: bool,
}

impl StrongAccumulator {
    fn new() -> Self {
        Self {
            score: 0.0,
            active: false,
        }
    }
    /// 喂一帧；返回 Some(true) 表示刚触发为讲话中。
    fn feed(&mut self, above: bool) -> Option<bool> {
        if above {
            self.score = (self.score + 1.0).min(10.0);
            if !self.active && self.score >= 2.0 {
                self.active = true;
                return Some(true);
            }
        } else {
            self.score *= 0.8;
        }
        None
    }
    /// 停话满 900ms 后释放；返回 Some(false) 表示刚恢复安静。
    fn release(&mut self) -> Option<bool> {
        if self.active {
            self.active = false;
            self.score = 0.0;
            return Some(false);
        }
        None
    }
    fn active(&self) -> bool {
        self.active
    }
}

fn heal_silent_mic_input() -> Option<String> {
    unsafe {
        let co = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = co.is_ok();
        let mut note: Option<String> = None;
        let attempt = (|| -> windows::core::Result<()> {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let dev = en.GetDefaultAudioEndpoint(eCapture, eConsole)?;
            let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
            let muted = vol.GetMute()?.as_bool();
            let level = vol.GetMasterVolumeLevelScalar()?;
            if should_heal_input(muted, level) {
                let _ = vol.SetMute(false, std::ptr::null());
                let _ = vol.SetMasterVolumeLevelScalar(0.80, std::ptr::null());
                let now = vol.GetMasterVolumeLevelScalar().unwrap_or(0.80);
                let m2 = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                note = Some(format!(
                    "系统麦克风输入音量过低（原来 muted={muted} level={:.0}%），已自动调到 {:.0}% / muted={m2}",
                    level * 100.0,
                    now * 100.0
                ));
            }
            Ok(())
        })();
        if let Err(e) = attempt {
            // 拿不到端点音量就算了，不影响正常开麦
            let _ = e;
        }
        if should_uninit {
            CoUninitialize();
        }
        note
    }
}

const RATE: u32 = 16_000;
const BUF_SAMPLES: usize = 1600; // 100ms
const BUF_BYTES: u32 = (BUF_SAMPLES * 2) as u32;
const BUFS: usize = 6;

struct MicBuf {
    hdr: WAVEHDR,
    data: [i16; BUF_SAMPLES],
}

pub struct MicDetector {
    speaking: Arc<AtomicBool>,
    strong: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl MicDetector {
    /// 打开默认录音设备；无设备/被占用返回 None。
    pub fn start() -> Option<MicDetector> {
        if let Some(note) = heal_silent_mic_input() {
            hc_base::info!("{}", note);
        }
        let speaking = Arc::new(AtomicBool::new(false));
        let strong = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let sp2 = speaking.clone();
        let st2 = strong.clone();
        let stop2 = stop.clone();
        // 先在本线程打开设备，失败就不起线程
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut h = HWAVEIN::default();
        // SAFETY: fmt 在调用期间有效；CALLBACK_NULL 表示不用回调。
        let rc = unsafe {
            waveInOpen(
                Some(&mut h as *mut HWAVEIN),
                WAVE_MAPPER,
                &fmt,
                0,
                0,
                CALLBACK_NULL,
            )
        };
        if rc != 0 {
            return None;
        }
        let h_raw = h.0 as usize;
        let join = std::thread::Builder::new()
            .name("hc-mic".into())
            .spawn(move || {
                // SAFETY: HWAVEIN 是 WinMM 句柄（指针值），在 stop/join 前由本线程独占使用。
                let h = HWAVEIN(h_raw as *mut core::ffi::c_void);
                mic_thread(h, sp2, st2, stop2)
            })
            .ok()?;
        Some(MicDetector {
            speaking,
            strong,
            stop,
            join: Some(join),
        })
    }

    pub fn speaking(&self) -> bool {
        self.speaking.load(Ordering::Relaxed)
    }

    pub fn strong(&self) -> bool {
        self.strong.load(Ordering::Relaxed)
    }
}

impl Drop for MicDetector {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn mic_thread(
    h: HWAVEIN,
    speaking: Arc<AtomicBool>,
    strong: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    let mut bufs: Vec<Box<MicBuf>> = (0..BUFS)
        .map(|_| {
            let mut b = Box::new(MicBuf {
                hdr: WAVEHDR::default(),
                data: [0i16; BUF_SAMPLES],
            });
            let ptr = b.data.as_mut_ptr() as *mut u8;
            b.hdr.lpData = PSTR(ptr);
            b.hdr.dwBufferLength = BUF_BYTES;
            b
        })
        .collect();
    // SAFETY: bufs 在函数期间保持存活；每个 WAVEHDR 已设置合法缓冲区。
    unsafe {
        for b in bufs.iter_mut() {
            let _ = waveInPrepareHeader(
                h,
                &mut b.hdr as *mut WAVEHDR,
                std::mem::size_of::<WAVEHDR>() as u32,
            );
            let _ = waveInAddBuffer(
                h,
                &mut b.hdr as *mut WAVEHDR,
                std::mem::size_of::<WAVEHDR>() as u32,
            );
        }
        let _ = waveInStart(h);
    }
    let mut noise: f32 = 0.012;
    let mut above_since: Option<Instant> = None;
    let mut last_voice: Option<Instant> = None;
    let mut strong_acc = StrongAccumulator::new();
    let mut strong_last: Option<Instant> = None;
    let mut is_speaking = false;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        for b in bufs.iter_mut() {
            // SAFETY: 只读取仍归本线程所有的 WAVEHDR 标志与已录制长度。
            let done = (b.hdr.dwFlags & WHDR_DONE) != 0;
            if !done {
                continue;
            }
            let n = (b.hdr.dwBytesRecorded as usize / 2).min(BUF_SAMPLES);
            let mut sum = 0.0f64;
            for v in &b.data[..n] {
                let x = *v as f64 / 32768.0;
                sum += x * x;
            }
            let rms = if n > 0 {
                (sum / n as f64).sqrt() as f32
            } else {
                0.0
            };
            // 重新入队（只清 DONE，保留 PREPARED 标志与已 prepare 的缓冲区）
            b.hdr.dwFlags &= !WHDR_DONE;
            b.hdr.dwBytesRecorded = 0;
            b.hdr.dwBufferLength = BUF_BYTES;
            // SAFETY: h 有效，b 是已 prepare 的 buffer，重新 add 即可循环录音。
            unsafe {
                let _ = waveInAddBuffer(
                    h,
                    &mut b.hdr as *mut WAVEHDR,
                    std::mem::size_of::<WAVEHDR>() as u32,
                );
            }
            let thr = speech_threshold(noise);
            // 2026-12-28：强讲话阈值改用更贴合本机低增益麦克风的曲线（旧公式最小 0.10，高于正常讲话 RMS）。
            let thr_strong = strong_threshold(noise);
            if rms > thr {
                if above_since.is_none() {
                    above_since = Some(now);
                }
                last_voice = Some(now);
                if !is_speaking
                    && now.duration_since(above_since.unwrap_or(now)) >= Duration::from_millis(120)
                {
                    is_speaking = true;
                    speaking.store(true, Ordering::Relaxed);
                }
            } else {
                above_since = None;
                if is_speaking
                    && now.duration_since(last_voice.unwrap_or(now)) >= Duration::from_millis(650)
                {
                    is_speaking = false;
                    speaking.store(false, Ordering::Relaxed);
                }
            }
            // 背景/外放回声低于强讲话线时持续刷新噪声基线（不再被普通讲话状态卡住不更新），
            // 保证持续外放音乐时强讲话阈值能跟着抬起来；真人说话高于阈值时噪声几乎不被抬高。
            if rms <= thr_strong {
                noise = (noise * 0.85 + rms * 0.15).max(0.005);
            }
            if rms > thr_strong {
                strong_last = Some(now);
                if strong_acc.feed(true) == Some(true) {
                    strong.store(true, Ordering::Relaxed);
                }
            } else {
                strong_acc.feed(false);
                if strong_acc.active()
                    && now.duration_since(strong_last.unwrap_or(now)) >= Duration::from_millis(900)
                    && strong_acc.release() == Some(false)
                {
                    strong.store(false, Ordering::Relaxed);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    // SAFETY: 停止并释放设备与所有 buffer。
    unsafe {
        let _ = waveInReset(h);
        for b in bufs.iter_mut() {
            let _ = waveInUnprepareHeader(
                h,
                &mut b.hdr as *mut WAVEHDR,
                std::mem::size_of::<WAVEHDR>() as u32,
            );
        }
        let _ = waveInClose(h);
    }
}

#[cfg(test)]
mod tests {
    use super::{should_heal_input, speech_threshold, strong_threshold, StrongAccumulator};

    #[test]
    fn heals_only_muted_or_near_zero_input() {
        assert!(should_heal_input(true, 0.8));
        assert!(should_heal_input(false, 0.0));
        assert!(should_heal_input(false, 0.04));
        assert!(!should_heal_input(false, 0.05));
        assert!(!should_heal_input(false, 0.8));
    }

    #[test]
    fn strong_threshold_catches_normal_speech_but_not_music_bleed() {
        // 安静房间（底噪 ~0.006）：阈值夹到 0.030，正常讲话 RMS 0.045~0.06 要能越过强讲话线
        let quiet = strong_threshold(0.006);
        assert!(
            (quiet - 0.030).abs() < 1e-6,
            "quiet strong threshold={quiet}"
        );
        assert!(quiet < 0.045, "正常讲话 RMS 0.045 应越过强讲话线");
        // 持续外放音乐（实测噪声基线 ~0.014，串音峰值 ~0.0286）：阈值抬到 ~0.0316
        let music = strong_threshold(0.014);
        assert!(
            (music - 0.0316).abs() < 1e-4,
            "music strong threshold={music}"
        );
        assert!(0.0286 < music);
        // 普通讲话阈值按低增益麦重标定
        let sp_quiet = speech_threshold(0.006);
        assert!(
            (sp_quiet - 0.030).abs() < 1e-6,
            "speech threshold={sp_quiet}"
        );
        // 上下限夹住
        assert_eq!(strong_threshold(0.0), 0.030);
        assert_eq!(strong_threshold(1.0), 0.09);
        assert_eq!(speech_threshold(1.0), 0.09);
    }

    #[test]
    fn strong_accumulator_triggers_on_speech_bursts_not_music() {
        // 实测外放音乐串音（100ms 帧 RMS，0.006~0.029），不应误触发智能暂停
        let bgm = [
            0.014, 0.016, 0.020, 0.018, 0.018, 0.016, 0.016, 0.025, 0.021, 0.020, 0.017, 0.016,
            0.014, 0.022, 0.024, 0.026, 0.027, 0.0286, 0.019, 0.015,
        ];
        let thr = strong_threshold(0.014);
        let mut acc = StrongAccumulator::new();
        let mut trig = false;
        for r in bgm {
            if r > thr {
                if acc.feed(true) == Some(true) {
                    trig = true;
                }
            } else {
                acc.feed(false);
            }
        }
        assert!(!trig, "music bleed must not trigger smart pause");

        // 实测“外放音乐 + 清晰人声”帧（含音节间停顿）：应触发，且停话后由 release 释放
        let speech = [
            0.023, 0.021, 0.020, 0.015, 0.019, 0.021, 0.043, 0.017, 0.019, 0.024, 0.049, 0.057,
            0.025, 0.028, 0.019, 0.023, 0.045, 0.026, 0.021, 0.018, 0.034, 0.045, 0.036, 0.026,
            0.034, 0.030, 0.043, 0.041, 0.024, 0.011,
        ];
        let mut acc2 = StrongAccumulator::new();
        let mut at = None;
        for (i, r) in speech.iter().enumerate() {
            if *r > thr {
                if acc2.feed(true) == Some(true) {
                    at = Some(i);
                }
            } else {
                acc2.feed(false);
            }
        }
        assert!(at.is_some(), "speech over music must trigger smart pause");
        assert!(at.unwrap() <= 11, "triggered at frame {:?}", at);
        assert_eq!(acc2.release(), Some(false));
        assert_eq!(acc2.release(), None);
    }
}
