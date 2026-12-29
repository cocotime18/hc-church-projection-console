//! `AudioPlayer`（P5-10）：Media Foundation `IMFSourceReader` 解码 → WASAPI 共享模式渲染线程出声。
//!
//! 结构：
//! - `open(path)` 起一条“解码 + 写设备”合并线程（COM MTA），线程内：
//!   1) 取默认输出设备（eRender/eConsole）的 `IAudioClient`，按 `GetMixFormat` 初始化共享模式（100ms 缓冲）；
//!   2) 建 `IMFSourceReader`（只选音频流），输出类型设成混音同格式 PCM/float（MF 负责重采样/混声道）；
//!   3) 主循环：读样本填缓冲（上限 ~300ms）→ 把可用帧写进渲染缓冲（软件音量/静音在这里乘）→ 3ms 轮询；
//! - `seek` 清本地缓冲 + `SetCurrentPosition` + 尽力 flush 设备缓冲（`Stop`/`Reset`）；
//! - `position_ms` 以“已写入设备的帧数”推进（`base_ms + frames*1000/rate`），粒度约 3ms；
//! - 支持 mp3 / wav / m4a / aac 以及视频文件里的音轨（mp4 的 AAC 等）。
//!
//! 说明：P5-10 首版为软混音共享模式；BGM 闪避 / 多路会话（P6-3/P6-4）不在本步。

use crate::MediaEvent;
use hc_base::err::{HcError, Result};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::{PCWSTR, PROPVARIANT};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFSample, IMFSourceReader, MFAudioFormat_Float, MFAudioFormat_PCM,
    MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio,
    MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_PD_DURATION, MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

const AUDIO_STREAM: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const ALL_STREAMS: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const MEDIASOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
/// 共享模式设备缓冲时长（100ns 单位：100ms）。
const BUFFER_HNS: i64 = 1_000_000;

/// 混音格式（`IAudioClient::GetMixFormat`，也就是 SourceReader 的输出格式）。
#[derive(Debug, Clone, Copy)]
struct MixInfo {
    channels: u16,
    rate: u32,
    bits: u16,
    block_align: u16,
    is_float: bool,
}

impl MixInfo {
    fn bytes_per_sec(&self) -> u32 {
        self.rate * self.block_align as u32
    }
}

// ───────────────────────────── WASAPI 渲染端（仅音频线程持有） ─────────────────────────────

struct WasapiOut {
    client: IAudioClient,
    render: IAudioRenderClient,
    buffer_frames: u32,
    info: MixInfo,
    started: bool,
}

impl WasapiOut {
    /// 取默认输出设备并按混音格式初始化共享模式。
    unsafe fn new() -> std::result::Result<(WasapiOut, MixInfo), String> {
        let enumr: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|e| format!("MMDeviceEnumerator 创建失败（无音频设备?）: {e}"))?;
        let device = enumr
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| format!("GetDefaultAudioEndpoint 失败（没有播放设备?）: {e}"))?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("IAudioClient Activate 失败: {e}"))?;
        let pfmt: *mut WAVEFORMATEX = client
            .GetMixFormat()
            .map_err(|e| format!("GetMixFormat 失败: {e}"))?;
        let info = {
            let wf = *pfmt;
            let tag = if wf.wFormatTag == 0xFFFE {
                // WAVE_FORMAT_EXTENSIBLE：真实格式在 SubFormat GUID 的 data1 低 16 位（1=PCM，3=IEEE_FLOAT）
                let ext = &*(pfmt as *const WAVEFORMATEXTENSIBLE);
                (ext.SubFormat.data1 & 0xFFFF) as u16
            } else {
                wf.wFormatTag
            };
            MixInfo {
                channels: wf.nChannels,
                rate: wf.nSamplesPerSec,
                bits: wf.wBitsPerSample,
                block_align: wf.nBlockAlign,
                is_float: tag == 3,
            }
        };
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER_HNS, 0, pfmt, None);
        CoTaskMemFree(Some(pfmt as *const core::ffi::c_void));
        init.map_err(|e| format!("IAudioClient::Initialize 失败: {e}"))?;
        let buffer_frames = client
            .GetBufferSize()
            .map_err(|e| format!("GetBufferSize 失败: {e}"))?;
        let render: IAudioRenderClient = client
            .GetService()
            .map_err(|e| format!("GetService<IAudioRenderClient> 失败: {e}"))?;
        Ok((
            WasapiOut {
                client,
                render,
                buffer_frames,
                info,
                started: false,
            },
            info,
        ))
    }

    unsafe fn start(&mut self) {
        if !self.started {
            let _ = self.client.Start();
            self.started = true;
        }
    }

    unsafe fn stop(&mut self) {
        if self.started {
            let _ = self.client.Stop();
            self.started = false;
        }
    }

    /// 尽力清空设备里还没播的在途数据（seek/重播时）。
    unsafe fn flush(&mut self) {
        self.stop();
        // 共享模式下 Reset 可用则直接清；失败也不影响（最多残留 ~100ms 旧声）。
        if self.client.Reset().is_ok() {
            return;
        }
        // 回退：把整块缓冲拿过来再以 0 帧归还 → 丢弃在途帧。
        if let Ok(p) = self.render.GetBuffer(self.buffer_frames) {
            if !p.is_null() {
                let _ = self.render.ReleaseBuffer(0, 0);
            }
        }
    }

    unsafe fn padding(&self) -> u32 {
        self.client.GetCurrentPadding().unwrap_or(0)
    }

    /// 写 `frames` 帧（data 长度 = frames*block_align），按 `vol` 做软件音量。
    unsafe fn write(&self, data: &[u8], frames: u32, vol: f32) -> bool {
        let Ok(p) = self.render.GetBuffer(frames) else {
            return false;
        };
        if p.is_null() {
            return false;
        }
        let n = frames as usize * self.info.block_align as usize;
        if data.len() < n {
            let _ = self.render.ReleaseBuffer(frames, 0);
            return false;
        }
        let dst = std::slice::from_raw_parts_mut(p, n);
        if (vol - 1.0).abs() < 1e-4 {
            dst.copy_from_slice(&data[..n]);
        } else if self.info.is_float && self.info.bits == 32 {
            for (d, s) in dst.chunks_exact_mut(4).zip(data[..n].chunks_exact(4)) {
                let f = f32::from_le_bytes([s[0], s[1], s[2], s[3]]) * vol;
                d.copy_from_slice(&f.to_le_bytes());
            }
        } else if !self.info.is_float && self.info.bits == 16 {
            for (d, s) in dst.chunks_exact_mut(2).zip(data[..n].chunks_exact(2)) {
                let v = i16::from_le_bytes([s[0], s[1]]) as f32 * vol;
                let v = v.clamp(-32768.0, 32767.0) as i16;
                d.copy_from_slice(&v.to_le_bytes());
            }
        } else {
            dst.copy_from_slice(&data[..n]); // 其他位深首版不做音量（极少见）
        }
        self.render.ReleaseBuffer(frames, 0).is_ok()
    }
}

// ───────────────────────────── SourceReader 音频解码（仅音频线程持有） ─────────────────────────────

struct AudioDecoder {
    reader: IMFSourceReader,
    duration_ms: i64,
}

impl AudioDecoder {
    unsafe fn open(src: &str, info: &MixInfo) -> std::result::Result<AudioDecoder, String> {
        let url = crate::source_wide(src)?;
        let reader = MFCreateSourceReaderFromURL(PCWSTR(url.as_ptr()), None::<&IMFAttributes>)
            .map_err(|e| format!("MFCreateSourceReaderFromURL: {e}"))?;
        reader
            .SetStreamSelection(ALL_STREAMS, false)
            .map_err(|e| format!("关闭全部流失败: {e}"))?;
        reader
            .GetNativeMediaType(AUDIO_STREAM, 0)
            .map_err(|e| format!("文件中没有音频流: {e}"))?;
        reader
            .SetStreamSelection(AUDIO_STREAM, true)
            .map_err(|e| format!("选中音频流失败: {e}"))?;
        let out = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(|e| format!("设主类型失败: {e}"))?;
        let sub = if info.is_float {
            MFAudioFormat_Float
        } else {
            MFAudioFormat_PCM
        };
        out.SetGUID(&MF_MT_SUBTYPE, &sub)
            .map_err(|e| format!("设 PCM 失败: {e}"))?;
        out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, info.channels as u32)
            .map_err(|e| format!("设声道数失败: {e}"))?;
        out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, info.rate)
            .map_err(|e| format!("设采样率失败: {e}"))?;
        out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, info.bits as u32)
            .map_err(|e| format!("设位深失败: {e}"))?;
        out.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, info.block_align as u32)
            .map_err(|e| format!("设 block_align 失败: {e}"))?;
        out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, info.bytes_per_sec())
            .map_err(|e| format!("设 avg_bytes_per_sec 失败: {e}"))?;
        reader
            .SetCurrentMediaType(AUDIO_STREAM, None, &out)
            .map_err(|e| format!("设置 PCM 输出类型失败: {e}"))?;
        let duration_ms = reader
            .GetPresentationAttribute(MEDIASOURCE, &MF_PD_DURATION)
            .ok()
            .and_then(|pv| crate::prop_u64(&pv))
            .map(|v| (v / 10_000) as i64)
            .unwrap_or(0);
        Ok(AudioDecoder {
            reader,
            duration_ms,
        })
    }

    /// 读一段解码后的 PCM 追加到 `out`，直到 `out.len() >= cap` 或 EOS；返回 true 表示 EOS。
    fn pump(&self, out: &mut Vec<u8>, cap: usize) -> std::result::Result<bool, String> {
        loop {
            let mut flags: u32 = 0;
            let mut ts: i64 = 0;
            let mut sample: Option<IMFSample> = None;
            // SAFETY: 输出参数均为本地有效变量；sample 由 ReadSample 写出。
            unsafe {
                self.reader
                    .ReadSample(
                        AUDIO_STREAM,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut ts),
                        Some(&mut sample),
                    )
                    .map_err(|e| format!("ReadSample(audio): {e}"))?;
            }
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                return Ok(true);
            }
            if flags & (MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                return Err("音频解码错误（MF_SOURCE_READERF_ERROR）".into());
            }
            if let Some(sample) = sample {
                // SAFETY: sample 有效；ConvertToContiguousBuffer / Lock / Unlock 成对调用。
                unsafe {
                    let buf = sample
                        .ConvertToContiguousBuffer()
                        .map_err(|e| format!("ConvertToContiguousBuffer(audio): {e}"))?;
                    let mut ptr: *mut u8 = std::ptr::null_mut();
                    let mut len: u32 = 0;
                    buf.Lock(&mut ptr, None, Some(&mut len))
                        .map_err(|e| format!("Lock 音频缓冲失败: {e}"))?;
                    if !ptr.is_null() && len > 0 {
                        out.extend_from_slice(std::slice::from_raw_parts(ptr, len as usize));
                    }
                    let _ = buf.Unlock();
                }
                if out.len() >= cap {
                    return Ok(false);
                }
            }
        }
    }

    fn seek(&self, ms: i64) -> std::result::Result<(), String> {
        let pos = PROPVARIANT::from(ms.max(0) * 10_000);
        // SAFETY: GUID_NULL = 100ns 单位；pos 本地有效。
        unsafe {
            self.reader
                .SetCurrentPosition(&windows::core::GUID::zeroed(), &pos)
                .map_err(|e| format!("SetCurrentPosition(audio): {e}"))
        }
    }
}

// ───────────────────────────── 共享控制块 ─────────────────────────────

struct Shared {
    events: Mutex<VecDeque<MediaEvent>>,
    position_ms: AtomicI64,
    volume_bits: AtomicU32,
    muted: AtomicBool,
}

impl Shared {
    fn push_event(&self, ev: MediaEvent) {
        if let Ok(mut q) = self.events.lock() {
            q.push_back(ev);
        }
    }

    fn effective_volume(&self) -> f32 {
        if self.muted.load(Ordering::SeqCst) {
            0.0
        } else {
            f32::from_bits(self.volume_bits.load(Ordering::SeqCst)).clamp(0.0, 1.0)
        }
    }
}

#[derive(Default)]
struct CtrlState {
    playing: bool,
    stop: bool,
    loop_: bool,
    ended: bool,
    seek: Option<i64>,
}

struct Ctrl {
    st: Mutex<CtrlState>,
    cv: Condvar,
}

impl Ctrl {
    fn lock(&self) -> std::sync::MutexGuard<'_, CtrlState> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// 音频播放器（音频节目 / 视频音轨 / 背景视频音轨都用它）。
pub struct AudioPlayer {
    shared: Arc<Shared>,
    ctrl: Arc<Ctrl>,
    thread: Option<JoinHandle<()>>,
    duration_ms: i64,
    sample_rate: u32,
    channels: u16,
    is_float: bool,
    bits: u16,
}

impl AudioPlayer {
    /// 打开媒体文件的音轨（无音轨 / 无输出设备 / 解码器不支持时返回明确错误）。
    pub fn open(path: &Path) -> Result<AudioPlayer> {
        AudioPlayer::open_source(&path.to_string_lossy())
    }

    /// 打开媒体源（本地路径或 http/https 直链）的音轨。
    pub fn open_source(src: &str) -> Result<AudioPlayer> {
        let path = src.trim().to_string();
        let shared = Arc::new(Shared {
            events: Mutex::new(VecDeque::new()),
            position_ms: AtomicI64::new(0),
            volume_bits: AtomicU32::new(1.0f32.to_bits()),
            muted: AtomicBool::new(false),
        });
        let ctrl = Arc::new(Ctrl {
            st: Mutex::new(CtrlState::default()),
            cv: Condvar::new(),
        });
        let (tx, rx) = mpsc::sync_channel::<std::result::Result<(i64, MixInfo), String>>(1);
        let (s2, c2) = (shared.clone(), ctrl.clone());
        let handle = std::thread::Builder::new()
            .name("hc-audio-render".into())
            .spawn(move || audio_thread(path, s2, c2, tx))
            .map_err(|e| HcError::Invalid(format!("启动音频线程失败: {e}")))?;
        let (duration_ms, info) = match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
                let _ = handle.join();
                return Err(HcError::Invalid(e));
            }
            Err(_) => {
                {
                    let mut st = ctrl.lock();
                    st.stop = true;
                    ctrl.cv.notify_all();
                }
                let _ = handle.join();
                return Err(HcError::Timeout("音频播放器初始化超时（10s）".into()));
            }
        };
        Ok(AudioPlayer {
            shared,
            ctrl,
            thread: Some(handle),
            duration_ms,
            sample_rate: info.rate,
            channels: info.channels,
            is_float: info.is_float,
            bits: info.bits,
        })
    }

    pub fn duration_ms(&self) -> i64 {
        self.duration_ms
    }

    /// 当前位置（已写入设备缓冲的帧数换算；seek 后以目标位置为基准）。
    pub fn position_ms(&self) -> i64 {
        self.shared.position_ms.load(Ordering::SeqCst)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn is_float(&self) -> bool {
        self.is_float
    }

    pub fn bits(&self) -> u16 {
        self.bits
    }

    pub fn is_playing(&self) -> bool {
        self.ctrl.lock().playing
    }

    pub fn play(&self) {
        let mut st = self.ctrl.lock();
        if !st.playing {
            st.playing = true;
            self.ctrl.cv.notify_all();
        }
    }

    pub fn pause(&self) {
        let mut st = self.ctrl.lock();
        if st.playing {
            st.playing = false;
            self.ctrl.cv.notify_all();
        }
    }

    pub fn stop(&self) {
        let mut st = self.ctrl.lock();
        st.stop = true;
        st.playing = false;
        self.ctrl.cv.notify_all();
    }

    pub fn seek(&self, ms: i64) {
        let mut st = self.ctrl.lock();
        st.seek = Some(ms.max(0));
        self.ctrl.cv.notify_all();
    }

    pub fn set_volume(&self, v: f32) {
        self.shared
            .volume_bits
            .store(v.clamp(0.0, 1.0).to_bits(), Ordering::SeqCst);
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::SeqCst);
    }

    pub fn set_loop(&self, on: bool) {
        let mut st = self.ctrl.lock();
        st.loop_ = on;
        self.ctrl.cv.notify_all();
    }

    pub fn poll(&self) -> Option<MediaEvent> {
        self.shared
            .events
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

fn audio_thread(
    path: String,
    shared: Arc<Shared>,
    ctrl: Arc<Ctrl>,
    init_tx: SyncSender<std::result::Result<(i64, MixInfo), String>>,
) {
    // SAFETY: 新线程内初始化 MTA；函数退出前 CoUninitialize。
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() {
            let _ = init_tx.send(Err(format!("CoInitializeEx 失败: {hr:?}")));
            return;
        }
    }
    let init = (|| -> std::result::Result<(AudioDecoder, WasapiOut, MixInfo), String> {
        crate::mf_started()?;
        // SAFETY: 下面都是 COM/MF 调用，对象在本线程创建与释放。
        unsafe {
            let (wasapi, info) = WasapiOut::new()?;
            let dec = AudioDecoder::open(&path, &info)?;
            Ok((dec, wasapi, info))
        }
    })();
    let (dec, mut wasapi, info) = match init {
        Ok(v) => v,
        Err(e) => {
            let _ = init_tx.send(Err(e));
            // SAFETY: 与开头的 CoInitializeEx 配对。
            unsafe { CoUninitialize() };
            return;
        }
    };
    let _ = init_tx.send(Ok((dec.duration_ms, info)));

    let sr = info.rate.max(1) as u64;
    let bpf = (info.block_align as usize).max(2);
    let cap_bytes = (info.bytes_per_sec() as usize * 300) / 1000; // ~300ms 预读
    let mut buf: Vec<u8> = Vec::with_capacity(cap_bytes * 2);
    let mut base_ms: i64 = 0;
    let mut played_frames: u64 = 0;
    let mut eof = false;
    let mut ended_reported = false;
    let mut last_err: Option<String> = None;

    loop {
        // 1) 控制状态
        let (loop_flag, seek_to, paused);
        {
            let mut st = ctrl.lock();
            if st.stop {
                break;
            }
            if st.playing && st.ended {
                // 播完后再按播放 → 从头来
                st.ended = false;
                let _ = dec.seek(0);
                // SAFETY: wasapi 仅本线程访问。
                unsafe { wasapi.flush() };
                buf.clear();
                base_ms = 0;
                played_frames = 0;
                eof = false;
                ended_reported = false;
                shared.position_ms.store(0, Ordering::SeqCst);
            }
            seek_to = st.seek.take();
            loop_flag = st.loop_;
            paused = !st.playing;
        }
        // seek 在暂停时也要生效（旧实现暂停分支会把它丢掉：停止归零/暂停时拖动失效）
        if let Some(ms) = seek_to {
            let ms = ms.clamp(0, dec.duration_ms.max(0));
            if let Err(e) = dec.seek(ms) {
                shared.push_event(MediaEvent::Error(e));
            }
            buf.clear();
            // SAFETY: wasapi 仅本线程访问。
            unsafe { wasapi.flush() };
            base_ms = ms;
            played_frames = 0;
            eof = false;
            ended_reported = false;
            shared.position_ms.store(ms, Ordering::SeqCst);
            ctrl.lock().ended = false; // seek 之后按播放应从目标位置继续
        }
        if paused {
            // 暂停：停设备（设备缓冲保留，恢复后接着播），等唤醒
            // SAFETY: wasapi 仅本线程访问。
            unsafe { wasapi.stop() };
            let st = ctrl.lock();
            let _ = ctrl.cv.wait_timeout(st, Duration::from_millis(20));
            continue;
        }
        // 2) 设备启停（暂停时保留设备缓冲，恢复后接着播）
        // SAFETY: wasapi 仅本线程访问。
        unsafe {
            if !wasapi.started {
                wasapi.start();
            }
        }

        // 3) 预读解码
        while !eof && buf.len() < cap_bytes {
            match dec.pump(&mut buf, cap_bytes) {
                Ok(true) => eof = true,
                Ok(false) => {}
                Err(e) => {
                    if last_err.as_deref() != Some(e.as_str()) {
                        shared.push_event(MediaEvent::Error(e.clone()));
                        last_err = Some(e);
                    }
                    eof = true;
                }
            }
        }

        // 4) 写设备
        // SAFETY: wasapi 仅本线程访问。
        unsafe {
            let padding = wasapi.padding();
            let avail = wasapi.buffer_frames.saturating_sub(padding);
            if avail > 0 && buf.len() >= bpf {
                let frames = avail.min((buf.len() / bpf) as u32);
                if frames > 0 {
                    let vol = shared.effective_volume();
                    let n = frames as usize * bpf;
                    if wasapi.write(&buf[..n], frames, vol) {
                        buf.drain(..n);
                        played_frames += frames as u64;
                        shared.position_ms.store(
                            base_ms + (played_frames * 1000 / sr) as i64,
                            Ordering::SeqCst,
                        );
                    }
                }
            }
        }

        // 5) 播完 / 循环
        let device_padding = unsafe {
            // SAFETY: wasapi 仅本线程访问。
            wasapi.padding()
        };
        if eof && buf.is_empty() {
            if loop_flag {
                let _ = dec.seek(0);
                base_ms = 0;
                played_frames = 0;
                eof = false;
                ended_reported = false;
                shared.position_ms.store(0, Ordering::SeqCst);
            } else if !ended_reported && device_padding == 0 {
                ended_reported = true;
                shared.position_ms.store(dec.duration_ms, Ordering::SeqCst);
                shared.push_event(MediaEvent::Ended);
                let mut st = ctrl.lock();
                st.playing = false;
                st.ended = true;
                // SAFETY: wasapi 仅本线程访问。
                unsafe { wasapi.stop() };
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    // 退出前先停设备再释放 COM 对象
    // SAFETY: wasapi/dec 均为本线程创建的对象。
    unsafe {
        wasapi.stop();
    }
    drop(dec);
    drop(wasapi);
    // SAFETY: 与开头的 CoInitializeEx 配对。
    unsafe { CoUninitialize() };
}
