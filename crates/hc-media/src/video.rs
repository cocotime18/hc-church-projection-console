//! `VideoPlayer`（P5-10）：Media Foundation `IMFSourceReader` 解码视频 → `VideoFrame`（BGRA）。
//!
//! 结构：
//! - `open(path)` 起一条解码线程（COM MTA），线程内创建 SourceReader（只选视频流）并完成握手；
//! - 线程自带播放时钟：按帧 pts 定时把“最新一帧”放进 `Shared::frame`（旧帧被覆盖，不积压）；
//! - `take_frame()` 由投影窗 UI 线程取帧 → `hc-stage::StageRenderer::set_video_frame`；
//! - `play/pause/stop/seek/set_loop` 只改共享控制块（`Condvar` 唤醒解码线程），`poll()` 取事件。
//!
//! 解码路径（P6-2）：
//! 1. **DXVA/D3D11 管线优先**：建 D3D11 硬件设备（`VIDEO_SUPPORT`）→ `MFCreateDXGIDeviceManager` +
//!    `ResetDevice` → SourceReader 属性 `MF_SOURCE_READER_D3D_MANAGER` + `MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING`
//!    → 输出 RGB32（优先缩到 ≤1280 宽，Video Processor 在 GPU 上做缩放/转换，再回读到系统内存 BGRA）。
//! 2. 失败回退 **软解**：`MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING`（Video Processor MFT 软解 + 缩放）；
//!    输出仍是 RGB32（字节序 BGRA，alpha 统一置 255 供 D2D 预乘 alpha 位图直接绘制）。
//!
//! `VideoPlayer::pipeline()` 可查当前走的是哪条（`"dxva"` / `"soft"`）。

use crate::MediaEvent;
use hc_base::err::{HcError, Result};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{Interface, GUID, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFDXGIDeviceManager, IMFMediaType, IMFSample, IMFSourceReader,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateSourceReaderFromURL,
    MFMediaType_Video, MFVideoFormat_RGB32, MFVideoInterlace_Progressive, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_PD_DURATION, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_D3D_MANAGER, MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE,
};

const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL_STREAMS: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const MEDIASOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
/// 注入帧的最大宽度（等比缩放，偶数对齐）；投影窗 960×540 / 全屏 1080p 都够用。
const MAX_W: u32 = 1280;

/// 帧缓冲复用池（D4，2026-12-25）：以前 1080p 每帧 `copy_bgra` 都 `vec![0u8; w*h*4]`
/// （8.3MB × 30fps ≈ 250MB/s 分配/清零）；消费者用完帧（最后一个 Arc 引用 drop）后把 Vec 还池，
/// 解码线程下一帧直接复用（池上限 3 块，够 1 帧在用 + 1 帧在画 + 1 块余量）。
pub type FramePool = std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>;

/// 一帧解码结果（BGRA 紧排、顶行优先、alpha=255）。
#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
    /// 展示时间戳（毫秒，从片头起算）。
    pub pts_ms: i64,
    /// 帧释放时归还缓冲的池（构造时 Some；测试/手拼帧可为 None）。
    pool: Option<FramePool>,
}

impl Drop for VideoFrame {
    fn drop(&mut self) {
        // data 已被消费方 take 走（空 Vec）时不要把空壳塞回池子。
        if self.data.is_empty() {
            return;
        }
        if let Some(pool) = self.pool.take() {
            if let Ok(mut g) = pool.lock() {
                if g.len() < 3 {
                    g.push(std::mem::take(&mut self.data));
                }
            }
        }
    }
}

// ───────────────────────────── SourceReader 解码器（仅解码线程持有） ─────────────────────────────

struct VideoDecoder {
    reader: IMFSourceReader,
    w: u32,
    h: u32,
    duration_ms: i64,
    /// 实际解码管线：`"dxva"`（D3D11/DXVA 管线）/ `"soft"`（软解）
    pipeline: &'static str,
    /// DXVA 管线保活：设备管理器与 D3D11 设备（reader 依赖；声明在 reader 之后 = 先释放 reader）
    _dxgi_manager: Option<IMFDXGIDeviceManager>,
    _device: Option<ID3D11Device>,
    /// D4：帧缓冲复用池（消费者 drop 帧后还回来）
    pool: FramePool,
}

fn media_type_size(mt: &IMFMediaType) -> (u32, u32) {
    // SAFETY: mt 是有效的 IMFMediaType；MF_MT_FRAME_SIZE 为 UINT64（高 32 宽 / 低 32 高）。
    let v = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
    ((v >> 32) as u32, (v & 0xFFFF_FFFF) as u32)
}

/// 目标输出尺寸：宽 ≤ MAX_W，保持比例，偶数对齐（H.264/视频处理器要求）。
fn target_size(sw: u32, sh: u32) -> (u32, u32) {
    if sw == 0 || sh == 0 {
        return (0, 0);
    }
    if sw <= MAX_W {
        return ((sw + 1) & !1, (sh + 1) & !1);
    }
    let tw = MAX_W;
    let th = ((sh as u64 * tw as u64 + sw as u64 / 2) / sw as u64) as u32;
    (tw & !1, (th & !1).max(2))
}

/// 把 SourceReader 输出缓冲拷成紧排 BGRA（顶行优先；负 stride 时翻转行序；alpha 置 255）。
/// D4：结果写进调用方借出的 `out`（来自帧缓冲池，同尺寸原地复用，不再每帧分配 8MB）。
fn copy_bgra(
    ptr: *const u8,
    len: usize,
    w: u32,
    h: u32,
    stride: i32,
    out: &mut Vec<u8>,
) -> std::result::Result<(), String> {
    let (wu, hu) = (w as usize, h as usize);
    if wu == 0 || hu == 0 {
        return Err("视频帧尺寸为 0".into());
    }
    let row = wu * 4;
    let sabs = stride.unsigned_abs() as usize;
    let need = sabs * (hu - 1) + row;
    if sabs < row || len < need {
        return Err(format!("视频帧缓冲不足: len={len} 需要={need}"));
    }
    let total = row * hu;
    if out.len() != total {
        out.resize(total, 0);
    }
    for y in 0..hu {
        let sy = if stride >= 0 { y } else { hu - 1 - y };
        // SAFETY: 上面已校验 len ≥ sabs*(h-1)+row，sy*sabs+row ≤ len；ptr 来自 Lock 且未 Unlock。
        let src = unsafe { std::slice::from_raw_parts(ptr.add(sy * sabs), row) };
        let dst = &mut out[y * row..(y + 1) * row];
        dst.copy_from_slice(src);
        for px in dst.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    Ok(())
}

/// 建 D3D11 硬件设备 + MF 的 DXGI 设备管理器（DXVA 解码 / 高级视频处理器用）。
/// SAFETY: 调用方已完成 COM/MF 初始化；返回的 COM 对象须保活到 SourceReader 释放。
unsafe fn create_dxgi_manager() -> std::result::Result<(ID3D11Device, IMFDXGIDeviceManager), String>
{
    let mut device: Option<ID3D11Device> = None;
    let mut ctx: Option<ID3D11DeviceContext> = None;
    D3D11CreateDevice(
        None,
        D3D_DRIVER_TYPE_HARDWARE,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        Some(&mut ctx),
    )
    .map_err(|e| format!("D3D11CreateDevice: {e}"))?;
    let device = device.ok_or("D3D11CreateDevice 未返回设备")?;
    drop(ctx);
    // DXVA MFT 会在多个线程上使用设备：开多线程保护（ID3D10Multithread）
    if let Ok(mt) = device.cast::<ID3D10Multithread>() {
        let _ = mt.SetMultithreadProtected(true);
    }
    let mut token: u32 = 0;
    let mut mgr: Option<IMFDXGIDeviceManager> = None;
    MFCreateDXGIDeviceManager(&mut token, &mut mgr)
        .map_err(|e| format!("MFCreateDXGIDeviceManager: {e}"))?;
    let mgr = mgr.ok_or("MFCreateDXGIDeviceManager 返回空")?;
    mgr.ResetDevice(&device, token)
        .map_err(|e| format!("ResetDevice(D3D11): {e}"))?;
    Ok((device, mgr))
}

/// 建一个 RGB32（逐行 + 方形像素 + 指定尺寸）输出媒体类型。
/// SAFETY: MF 已初始化。
unsafe fn rgb32_type(w: u32, h: u32) -> std::result::Result<IMFMediaType, String> {
    let out = MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))?;
    out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
        .map_err(|e| format!("设主类型失败: {e}"))?;
    out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
        .map_err(|e| format!("设 RGB32 失败: {e}"))?;
    // 视频处理器/高级视频处理要求显式声明逐行 + 方形像素
    let _ = out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32);
    let _ = out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1);
    if w > 0 && h > 0 {
        out.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)
            .map_err(|e| format!("设输出尺寸失败: {e}"))?;
    }
    Ok(out)
}

/// 用给定属性建 SourceReader：只选视频流，输出 RGB32（先试缩到 ≤1280 宽，失败回退原生尺寸）。
/// `mgr` 为 `Some` → 带 `MF_SOURCE_READER_D3D_MANAGER`（DXVA 管线），`advanced` 再开高级视频处理；
/// `None` → 软解（`MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING`）。
/// SAFETY: url 为 NUL 结尾宽字符串；mgr（若有）须比返回的 reader 活得久。
unsafe fn open_reader(
    url: &[u16],
    mgr: Option<&IMFDXGIDeviceManager>,
    advanced: bool,
) -> std::result::Result<(IMFSourceReader, u32, u32, i64), String> {
    let mut attrs_opt: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut attrs_opt, 4).map_err(|e| format!("MFCreateAttributes: {e}"))?;
    let attrs = attrs_opt.ok_or("MFCreateAttributes 返回空")?;
    match mgr {
        Some(m) => {
            attrs
                .SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, m)
                .map_err(|e| format!("设 D3D 管理器失败: {e}"))?;
            if advanced {
                attrs
                    .SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
                    .map_err(|e| format!("启用高级视频处理失败: {e}"))?;
            }
        }
        None => {
            attrs
                .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
                .map_err(|e| format!("启用视频处理失败: {e}"))?;
        }
    }
    let reader = MFCreateSourceReaderFromURL(PCWSTR(url.as_ptr()), &attrs)
        .map_err(|e| format!("MFCreateSourceReaderFromURL: {e}"))?;
    reader
        .SetStreamSelection(ALL_STREAMS, false)
        .map_err(|e| format!("关闭全部流失败: {e}"))?;
    let native = reader
        .GetNativeMediaType(VIDEO_STREAM, 0)
        .map_err(|e| format!("文件中没有可解码的视频流: {e}"))?;
    reader
        .SetStreamSelection(VIDEO_STREAM, true)
        .map_err(|e| format!("选中视频流失败: {e}"))?;
    let (sw, sh) = media_type_size(&native);
    let (tw, th) = target_size(sw, sh);
    let mut last_err = String::new();
    let mut candidates: Vec<(u32, u32)> = Vec::new();
    if tw > 0 && th > 0 && (tw, th) != (sw, sh) {
        candidates.push((tw, th));
    }
    candidates.push((sw, sh));
    let mut chosen = false;
    for (cw, ch) in candidates {
        let out = rgb32_type(cw, ch)?;
        match reader.SetCurrentMediaType(VIDEO_STREAM, None, &out) {
            Ok(()) => {
                chosen = true;
                break;
            }
            Err(e) => last_err = format!("{cw}×{ch}: {e}"),
        }
    }
    if !chosen {
        return Err(format!(
            "设置 RGB32 输出类型失败（源 {sw}×{sh}）: {last_err}"
        ));
    }
    let cur = reader
        .GetCurrentMediaType(VIDEO_STREAM)
        .map_err(|e| format!("GetCurrentMediaType: {e}"))?;
    let (w, h) = media_type_size(&cur);
    let duration_ms = reader
        .GetPresentationAttribute(MEDIASOURCE, &MF_PD_DURATION)
        .ok()
        .and_then(|pv| crate::prop_u64(&pv))
        .map(|v| (v / 10_000) as i64)
        .unwrap_or(0);
    Ok((reader, w, h, duration_ms))
}

impl VideoDecoder {
    fn open(src: &str, pool: FramePool) -> std::result::Result<VideoDecoder, String> {
        let url = crate::source_wide(src)?;
        crate::mf_started()?;
        // SAFETY: url 为 NUL 结尾宽字符串；其余指针均为本地有效对象。
        unsafe {
            // ① DXVA/D3D11 管线优先：D3D11 硬件设备 → DXGI 设备管理器 → 高级视频处理（GPU 上缩放/转 RGB32）
            let hard_err: String = match create_dxgi_manager() {
                Ok((device, mgr)) => {
                    let mut last = String::new();
                    for advanced in [true, false] {
                        match open_reader(&url, Some(&mgr), advanced) {
                            Ok((reader, w, h, duration_ms)) => {
                                return Ok(VideoDecoder {
                                    reader,
                                    w,
                                    h,
                                    duration_ms,
                                    pipeline: "dxva",
                                    _dxgi_manager: Some(mgr),
                                    _device: Some(device),
                                    pool: pool.clone(),
                                });
                            }
                            Err(e) => last = format!("advanced={advanced}: {e}"),
                        }
                    }
                    last
                }
                Err(e) => e,
            };
            // ② 回退软解（首版路径）
            match open_reader(&url, None, false) {
                Ok((reader, w, h, duration_ms)) => Ok(VideoDecoder {
                    reader,
                    w,
                    h,
                    duration_ms,
                    pipeline: "soft",
                    _dxgi_manager: None,
                    _device: None,
                    pool: pool.clone(),
                }),
                Err(soft_err) => Err(format!(
                    "视频打开失败（硬解: {hard_err}；软解: {soft_err}）"
                )),
            }
        }
    }

    /// 读下一帧；`Ok(None)` = 到了流尾（EOS）。
    fn next_frame(&mut self) -> std::result::Result<Option<VideoFrame>, String> {
        loop {
            let mut flags: u32 = 0;
            let mut ts: i64 = 0;
            let mut sample: Option<IMFSample> = None;
            // SAFETY: 输出参数均为本地有效变量；sample 由 ReadSample 写出。
            unsafe {
                self.reader
                    .ReadSample(
                        VIDEO_STREAM,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut ts),
                        Some(&mut sample),
                    )
                    .map_err(|e| format!("ReadSample: {e}"))?;
            }
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                return Ok(None);
            }
            if flags & (MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                return Err("视频解码错误（MF_SOURCE_READERF_ERROR）".into());
            }
            if flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32) != 0 {
                // SAFETY: reader 有效；类型变化后重新读取当前尺寸。
                if let Ok(cur) = unsafe { self.reader.GetCurrentMediaType(VIDEO_STREAM) } {
                    let (w, h) = media_type_size(&cur);
                    if w > 0 && h > 0 {
                        self.w = w;
                        self.h = h;
                    }
                }
            }
            let Some(sample) = sample else {
                continue; // 流间隙（STREAMTICK）→ 继续读
            };
            // SAFETY: sample 有效；ConvertToContiguousBuffer / Lock / Unlock 成对调用。
            unsafe {
                let buf = sample
                    .ConvertToContiguousBuffer()
                    .map_err(|e| format!("ConvertToContiguousBuffer: {e}"))?;
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut len: u32 = 0;
                buf.Lock(&mut ptr, None, Some(&mut len))
                    .map_err(|e| format!("Lock 视频缓冲失败: {e}"))?;
                let stride = self
                    .reader
                    .GetCurrentMediaType(VIDEO_STREAM)
                    .ok()
                    .and_then(|mt| mt.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok())
                    .map(|v| v as i32)
                    .filter(|s| *s != 0)
                    .unwrap_or((self.w * 4) as i32);
                // D4：先从帧缓冲池取一块复用（消费者用完上一帧 drop 后会还回来），取不到才新分配。
                let mut data = self
                    .pool
                    .lock()
                    .ok()
                    .and_then(|mut g| g.pop())
                    .unwrap_or_default();
                let copied = copy_bgra(ptr, len as usize, self.w, self.h, stride, &mut data);
                let _ = buf.Unlock();
                copied?;
                return Ok(Some(VideoFrame {
                    w: self.w,
                    h: self.h,
                    data,
                    pts_ms: ts / 10_000,
                    pool: Some(self.pool.clone()),
                }));
            }
        }
    }

    fn seek(&mut self, ms: i64) -> std::result::Result<(), String> {
        let pos = PROPVARIANT::from(ms.max(0) * 10_000);
        // SAFETY: GUID_NULL 表示 100ns 单位；pos 本地有效。
        unsafe {
            self.reader
                .SetCurrentPosition(&GUID::zeroed(), &pos)
                .map_err(|e| format!("SetCurrentPosition: {e}"))
        }
    }
}

// ───────────────────────────── 共享控制块 ─────────────────────────────

struct Shared {
    frame: Mutex<Option<VideoFrame>>,
    events: Mutex<VecDeque<MediaEvent>>,
    position_ms: AtomicI64,
    /// D4：解码线程与消费方（display）共用的帧缓冲池 —— display 把上一帧用过的 Vec 还回来，下一帧解码原地复用。
    pool: FramePool,
}

impl Shared {
    fn push_event(&self, ev: MediaEvent) {
        if let Ok(mut q) = self.events.lock() {
            q.push_back(ev);
        }
    }
}

#[derive(Default)]
struct CtrlState {
    playing: bool,
    stop: bool,
    loop_: bool,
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

/// 视频播放器（解码线程 + 播放时钟）。
pub struct VideoPlayer {
    shared: Arc<Shared>,
    ctrl: Arc<Ctrl>,
    thread: Option<JoinHandle<()>>,
    duration_ms: i64,
    width: u32,
    height: u32,
    /// 实际解码管线（`"dxva"` / `"soft"`；诊断与测试用）
    pipeline: &'static str,
}

impl VideoPlayer {
    /// 打开视频文件并完成解码器握手（此时处于暂停状态，`play()` 后开始出帧）。
    pub fn open(path: &Path) -> Result<VideoPlayer> {
        VideoPlayer::open_source(&path.to_string_lossy())
    }

    /// 打开视频源（本地路径或 http/https 直链）并完成解码器握手。
    pub fn open_source(src: &str) -> Result<VideoPlayer> {
        let path = src.trim().to_string();
        let shared = Arc::new(Shared {
            frame: Mutex::new(None),
            events: Mutex::new(VecDeque::new()),
            position_ms: AtomicI64::new(0),
            pool: FramePool::default(),
        });
        let ctrl = Arc::new(Ctrl {
            st: Mutex::new(CtrlState::default()),
            cv: Condvar::new(),
        });
        let (tx, rx) = mpsc::sync_channel::<InitResult>(1);
        let (s2, c2) = (shared.clone(), ctrl.clone());
        let handle = std::thread::Builder::new()
            .name("hc-video-decode".into())
            .spawn(move || decode_thread(path, s2, c2, tx))
            .map_err(|e| HcError::Invalid(format!("启动视频解码线程失败: {e}")))?;
        let (duration_ms, width, height, pipeline) = match rx.recv_timeout(Duration::from_secs(10))
        {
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
                return Err(HcError::Timeout("视频解码器初始化超时（10s）".into()));
            }
        };
        Ok(VideoPlayer {
            shared,
            ctrl,
            thread: Some(handle),
            duration_ms,
            width,
            height,
            pipeline,
        })
    }

    /// 实际解码管线：`"dxva"`（D3D11/DXVA 优先）或 `"soft"`（失败回退软解）。
    pub fn pipeline(&self) -> &'static str {
        self.pipeline
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn duration_ms(&self) -> i64 {
        self.duration_ms
    }

    /// 当前播放位置（最近一次发布的帧 pts，或 seek/结束位置）。
    pub fn position_ms(&self) -> i64 {
        self.shared.position_ms.load(Ordering::SeqCst)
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

    /// 停止并结束解码线程（之后不能再 play）。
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

    pub fn set_loop(&self, on: bool) {
        let mut st = self.ctrl.lock();
        st.loop_ = on;
        self.ctrl.cv.notify_all();
    }

    /// 取走最新一帧（期间未取走的旧帧已被覆盖丢弃）。
    pub fn take_frame(&self) -> Option<VideoFrame> {
        self.shared.frame.lock().ok().and_then(|mut g| g.take())
    }

    /// D4（2026-12-25）：消费方（display）换下上一帧后，把它的像素缓冲还回帧池 —— 下一帧解码直接复用，
    /// 不再每帧 `vec![0u8; w*h*4]`（1080p 8.3MB × 30fps ≈ 250MB/s）。池上限 3 块。
    pub fn recycle_buffer(&self, data: Vec<u8>) {
        if data.is_empty() {
            return;
        }
        if let Ok(mut g) = self.shared.pool.lock() {
            if g.len() < 3 {
                g.push(data);
            }
        }
    }

    /// 取事件（FirstFrame / Ended / Error）。
    pub fn poll(&self) -> Option<MediaEvent> {
        self.shared
            .events
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
    }
}

/// 抓一帧生成视频缩略图 JPEG（旧版 `data/thumbs/<id>.jpg`，素材库/背景墙用）。
/// 打开视频→播放→等首帧（最多 ~4s）→缩放到宽 ≤ `max_w`（保持比例）→写 JPEG。
pub fn save_thumbnail(path: &Path, out: &Path, max_w: u32) -> Result<()> {
    let player = VideoPlayer::open(path)?;
    player.set_loop(false);
    player.play();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    let mut frame: Option<VideoFrame> = None;
    while std::time::Instant::now() < deadline {
        if let Some(f) = player.take_frame() {
            frame = Some(f);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let f = frame.ok_or_else(|| HcError::Invalid(format!("视频抓帧超时: {}", path.display())))?;
    if f.w == 0 || f.h == 0 || f.data.len() < (f.w * f.h * 4) as usize {
        return Err(HcError::Invalid("视频帧为空".into()));
    }
    let rgb = image::RgbImage::from_fn(f.w, f.h, |x, y| {
        let i = ((y * f.w + x) * 4) as usize;
        image::Rgb([f.data[i + 2], f.data[i + 1], f.data[i]])
    });
    let dynimg = image::DynamicImage::ImageRgb8(rgb);
    let w = max_w.max(64).min(f.w);
    let h = ((w as u64 * f.h as u64 + f.w as u64 / 2) / f.w as u64).max(1) as u32;
    let small = dynimg.resize_exact(w, h, image::imageops::FilterType::Triangle);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| HcError::Invalid(format!("建缩略图目录失败: {e}")))?;
    }
    let file = std::fs::File::create(out)
        .map_err(|e| HcError::Invalid(format!("写缩略图失败 {}: {e}", out.display())))?;
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(file, 82);
    enc.encode_image(&small)
        .map_err(|e| HcError::Invalid(format!("编码缩略图失败: {e}")))?;
    Ok(())
}

/// T01：抓帧结果（用于日志/测试断言 pts 与候选时间点）。
#[derive(Debug, Clone, Copy)]
pub struct ThumbInfo {
    pub width: u32,
    pub height: u32,
    pub used_ms: i64,
    pub pts_ms: i64,
}

/// 采样判断 BGRA 帧是否全黑/全白；返回 `Some("black")` / `Some("white")` / `None`（有画面）。
pub fn frame_blank_kind(f: &VideoFrame) -> Option<&'static str> {
    if f.w == 0 || f.h == 0 || f.data.len() < (f.w as usize * f.h as usize * 4) {
        return Some("black");
    }
    let mut n = 0u64;
    let mut dark = 0u64;
    let mut bright = 0u64;
    let mut sum = 0u64;
    let step = 8u32;
    let mut y = 0u32;
    while y < f.h {
        let mut x = 0u32;
        while x < f.w {
            let i = (y as usize * f.w as usize + x as usize) * 4;
            let b = f.data[i] as u64;
            let g = f.data[i + 1] as u64;
            let r = f.data[i + 2] as u64;
            // 整数亮度 Y = (77R + 150G + 29B) >> 8（0.299/0.587/0.114）
            let yv = (77 * r + 150 * g + 29 * b) >> 8;
            n += 1;
            sum += yv;
            if yv < 12 {
                dark += 1;
            }
            if yv > 245 {
                bright += 1;
            }
            x += step;
        }
        y += step;
    }
    if n == 0 {
        return Some("black");
    }
    let avg = sum / n;
    if dark * 100 >= n * 99 || avg < 8 {
        Some("black")
    } else if bright * 100 >= n * 99 || avg > 245 {
        Some("white")
    } else {
        None
    }
}

fn rgb_image_blank_kind(img: &image::RgbImage) -> Option<&'static str> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Some("black");
    }
    let mut n = 0u64;
    let mut dark = 0u64;
    let mut bright = 0u64;
    let mut sum = 0u64;
    let step_x = (w / 64).max(1);
    let step_y = (h / 64).max(1);
    let mut y = 0u32;
    while y < h {
        let mut x = 0u32;
        while x < w {
            let p = img.get_pixel(x, y);
            let yv = (77 * p[0] as u64 + 150 * p[1] as u64 + 29 * p[2] as u64) >> 8;
            n += 1;
            sum += yv;
            if yv < 12 {
                dark += 1;
            }
            if yv > 245 {
                bright += 1;
            }
            x += step_x;
        }
        y += step_y;
    }
    if n == 0 {
        return Some("black");
    }
    let avg = sum / n;
    if dark * 100 >= n * 99 || avg < 8 {
        Some("black")
    } else if bright * 100 >= n * 99 || avg > 245 {
        Some("white")
    } else {
        None
    }
}

fn next_tmp_path(out: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let base = out
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "thumb.jpg".into());
    let name = format!(".{base}.tmp-{}-{seq}", std::process::id());
    out.with_file_name(name)
}

/// 写 JPEG 到临时文件 → flush → 原子替换 `out`（避免 0 字节/半截文件）。
fn write_jpeg_atomic(img: &image::RgbImage, out: &Path, quality: u8) -> Result<()> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| HcError::Invalid(format!("建缩略图目录失败: {e}")))?;
    }
    let tmp = next_tmp_path(out);
    let res: std::result::Result<(), String> = (|| {
        let file = std::fs::File::create(&tmp)
            .map_err(|e| format!("创建临时缩略图失败 {}: {e}", tmp.display()))?;
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(file, quality);
        enc.encode_image(img)
            .map_err(|e| format!("编码缩略图失败: {e}"))?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(HcError::Invalid(e));
    }
    // Windows 上 rename 不能覆盖已存在目标：先删除旧目标（失败忽略），再 rename
    if out.exists() {
        let _ = std::fs::remove_file(out);
    }
    if let Err(e) = std::fs::rename(&tmp, out) {
        let _ = std::fs::remove_file(&tmp);
        return Err(HcError::Invalid(format!(
            "替换缩略图失败 {}: {e}",
            out.display()
        )));
    }
    Ok(())
}

fn bgra_frame_to_rgb(f: &VideoFrame) -> image::RgbImage {
    image::RgbImage::from_fn(f.w, f.h, |x, y| {
        let i = ((y * f.w + x) * 4) as usize;
        image::Rgb([f.data[i + 2], f.data[i + 1], f.data[i]])
    })
}

fn shrink_rgb(src: image::RgbImage, max_w: u32) -> image::RgbImage {
    let (iw, ih) = src.dimensions();
    if iw == 0 || ih == 0 {
        return src;
    }
    let w = max_w.max(32).min(iw);
    let h = ((w as u64 * ih as u64 + iw as u64 / 2) / iw as u64).max(1) as u32;
    image::imageops::resize(&src, w, h, image::imageops::FilterType::Triangle)
}

/// T01 新抓帧：先 `pause → 清槽 → seek(target) → 等 position_ms==target（seek 已被解码线程消费）→ play`，
/// 只接受 `frame.pts_ms + 20 >= target` 的帧（`VideoFrame` 自带 pts），黑/白帧换下一个候选点。
pub fn save_thumbnail_v2(path: &Path, out: &Path, max_w: u32) -> Result<ThumbInfo> {
    let player = match VideoPlayer::open(path) {
        Ok(p) => p,
        Err(e) => {
            // HEVC 等本机 Media Foundation 无解码器时 open 就失败，直接走 ffmpeg 兜底。
            return ffmpeg_thumbnail(path, out, max_w).map_err(|fe| {
                HcError::Invalid(format!(
                    "视频缩略图失败（MF 打不开视频）: {}：{e}；{fe}",
                    path.display()
                ))
            });
        }
    };
    player.set_loop(false);
    player.pause();
    let duration = player.duration_ms().max(0);
    let mut targets: Vec<i64> = Vec::new();
    if duration > 0 {
        let t1 = 1_000i64.min((duration as i128 * 15 / 100) as i64);
        let t2 = (duration as i128 * 35 / 100) as i64;
        let t3 = (duration as i128 * 60 / 100) as i64;
        let t4 = 1_500i64.min((duration as i128 * 50 / 100) as i64);
        for t in [t1, t2, t3, t4] {
            let t = t.clamp(0, duration.saturating_sub(1).max(0));
            if !targets.contains(&t) {
                targets.push(t);
            }
        }
        targets.sort_unstable();
    } else {
        targets = vec![0, 800, 1500, 3000];
    }
    let mut last_err = String::from("视频抓帧失败");
    for target in targets {
        // 清掉任何旧槽位帧，确保下面取到的一定是本次 seek 之后的帧
        while player.take_frame().is_some() {}
        player.pause();
        player.seek(target);
        // 等解码线程消费 seek：消费时会写 position_ms=target 并清空 frame/pending
        let seek_deadline = Instant::now() + Duration::from_millis(300);
        let mut seek_ack = false;
        while Instant::now() < seek_deadline {
            if player.position_ms() == target {
                seek_ack = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        if !seek_ack {
            last_err = format!("seek 未被解码线程确认（target={target}ms）");
            continue;
        }
        player.play();
        let deadline = Instant::now() + Duration::from_millis(2500);
        let mut got_blank = false;
        while Instant::now() < deadline {
            if let Some(f) = player.take_frame() {
                if f.pts_ms + 20 < target {
                    // 防御：正常 seek 后 skip_until 已丢弃这种帧
                    continue;
                }
                let blank = frame_blank_kind(&f);
                if blank.is_none() {
                    if f.w == 0 || f.h == 0 || f.data.len() < (f.w * f.h * 4) as usize {
                        last_err = "视频帧数据为空".into();
                        continue;
                    }
                    let rgb = shrink_rgb(bgra_frame_to_rgb(&f), max_w);
                    let (ow, oh) = rgb.dimensions();
                    write_jpeg_atomic(&rgb, out, 82)?;
                    player.pause();
                    return Ok(ThumbInfo {
                        width: ow,
                        height: oh,
                        used_ms: target,
                        pts_ms: f.pts_ms,
                    });
                } else {
                    let blank = blank.unwrap_or("黑");
                    last_err = format!("候选点 {target}ms 取到{blank}帧（pts={}ms）", f.pts_ms);
                    got_blank = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        player.pause();
        if !got_blank {
            last_err = format!("候选点 {target}ms 抓帧超时");
        }
    }
    // Media Foundation 抽帧失败（HEVC 无解码器 / 暗场火花被判全黑等）：用本机 ffmpeg 兜底再试。
    match ffmpeg_thumbnail(path, out, max_w) {
        Ok(info) => return Ok(info),
        Err(fe) => {
            last_err = format!("{last_err}；{fe}");
        }
    }
    Err(HcError::Invalid(format!(
        "视频缩略图失败（全黑/超时）: {}：{last_err}",
        path.display()
    )))
}

/// 视频抓帧兜底：Media Foundation 对部分 HEVC/黑底火花视频会判「全黑」或 HEVC 无解码器，
/// 改用本机 ffmpeg 抽帧（路径优先环境变量 HC_FFMPEG，其次常见安装位置/程序目录/PATH）。
fn ffmpeg_candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("HC_FFMPEG") {
        if !p.trim().is_empty() {
            v.push(PathBuf::from(p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            v.push(dir.join("ffmpeg.exe"));
            v.push(dir.join("FFModules").join("ffmpeg.exe"));
            v.push(dir.join("FFModules").join("Encoder").join("ffmpeg.exe"));
            if let Some(up) = dir.parent() {
                v.push(up.join("ffmpeg.exe"));
            }
        }
    }
    for p in [
        r"D:\Green soft\格式工厂\FFModules\Encoder\ffmpeg.exe",
        r"D:\Green soft\格式工厂\FFModules\ffmpeg.exe",
        r"D:\Green soft\格式工厂\App\FormatFactory\FFModules\ffmpeg.exe",
        r"C:\ffmpeg\bin\ffmpeg.exe",
        r"C:\Program Files\ffmpeg\bin\ffmpeg.exe",
    ] {
        v.push(PathBuf::from(p));
    }
    v.push(PathBuf::from("ffmpeg"));
    v
}

fn ffmpeg_scale_filter(max_w: u32) -> String {
    // ffmpeg 滤镜里的逗号要转义，否则被当成下一个滤镜分隔符。
    format!("scale=min({max_w}\\,iw):-2")
}

/// ffmpeg 兜底抓帧的“纯黑”判定：只拒绝真正全黑/纯白帧（测试要求全黑视频必须失败），
/// 暗场里带小火苗/少量高光的视频（如 1753549068593.mp4）仍可用，不能像 MF 那样按 99% 暗像素误杀。
fn ffmpeg_frame_too_black(img: &image::RgbImage) -> bool {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return true;
    }
    let mut n = 0u64;
    let mut sum = 0u64;
    let mut dark = 0u64;
    let mut max = 0u32;
    let step_x = (w / 64).max(1);
    let step_y = (h / 64).max(1);
    let mut y = 0u32;
    while y < h {
        let mut x = 0u32;
        while x < w {
            let p = img.get_pixel(x, y);
            let yv = (77 * p[0] as u64 + 150 * p[1] as u64 + 29 * p[2] as u64) >> 8;
            n += 1;
            sum += yv;
            if yv < 12 {
                dark += 1;
            }
            if yv as u32 > max {
                max = yv as u32;
            }
            x += step_x;
        }
        y += step_y;
    }
    if n == 0 {
        return true;
    }
    let avg = sum as f64 / n as f64;
    max < 8 || (avg < 1.0 && dark * 1000 >= n * 995)
}

fn ffmpeg_thumbnail(path: &Path, out: &Path, max_w: u32) -> Result<ThumbInfo> {
    if let Some(parent) = out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut last_err = String::from("未找到可用的 ffmpeg");
    for exe in ffmpeg_candidates() {
        for sec in [1u32, 0, 3] {
            let tmp = out.with_file_name(format!(
                ".{}.ff-{}-{}.jpg",
                out.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "thumb.jpg".into()),
                std::process::id(),
                sec
            ));
            let _ = std::fs::remove_file(&tmp);
            let mut cmd = std::process::Command::new(&exe);
            cmd.arg("-y")
                .arg("-v")
                .arg("error")
                .arg("-ss")
                .arg(sec.to_string())
                .arg("-i")
                .arg(path)
                .arg("-frames:v")
                .arg("1")
                .arg("-vf")
                .arg(ffmpeg_scale_filter(max_w))
                .arg(&tmp);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
            }
            let output = match cmd.output() {
                Ok(o) => o,
                Err(e) => {
                    last_err = format!("{}: 启动失败 {e}", exe.display());
                    break;
                }
            };
            let ok = output.status.success();
            let size = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
            if ok && size > 512 {
                match image::open(&tmp) {
                    Ok(img) => {
                        let rgb = img.to_rgb8();
                        if ffmpeg_frame_too_black(&rgb) {
                            last_err = format!("ffmpeg @ {sec}s: 抓到全黑帧");
                            let _ = std::fs::remove_file(&tmp);
                            continue;
                        }
                        let (w, h) = rgb.dimensions();
                        if out.exists() {
                            let _ = std::fs::remove_file(out);
                        }
                        if let Err(e) = std::fs::rename(&tmp, out) {
                            let _ = std::fs::remove_file(&tmp);
                            return Err(HcError::Invalid(format!(
                                "替换缩略图失败 {}: {e}",
                                out.display()
                            )));
                        }
                        return Ok(ThumbInfo {
                            width: w,
                            height: h,
                            used_ms: (sec * 1000) as i64,
                            pts_ms: (sec * 1000) as i64,
                        });
                    }
                    Err(e) => last_err = format!("ffmpeg 输出无法解码: {e}"),
                }
            } else {
                last_err = format!(
                    "{} @ {sec}s: {}",
                    exe.display(),
                    String::from_utf8_lossy(&output.stderr)
                        .trim()
                        .chars()
                        .take(160)
                        .collect::<String>()
                );
            }
            let _ = std::fs::remove_file(&tmp);
        }
    }
    Err(HcError::Invalid(format!("ffmpeg 兜底失败：{last_err}")))
}

/// T01 图片缩略图（jpg/png/webp/bmp/gif 首帧）：≤60MB 才解码，≤max_w 宽保持比例，原子写 JPEG。
pub fn save_image_thumbnail(path: &Path, out: &Path, max_w: u32) -> Result<ThumbInfo> {
    let meta = std::fs::metadata(path)
        .map_err(|e| HcError::Invalid(format!("读图片信息失败 {}: {e}", path.display())))?;
    if meta.len() > 60 * 1024 * 1024 {
        return Err(HcError::Invalid(format!(
            "图片过大（{} MB > 60 MB），不生成缩略图",
            meta.len() / 1_048_576
        )));
    }
    // 按文件内容嗅探真实格式，不信扩展名：素材库里存在 .png 实际是 JPEG 的文件，
    // `image::open` 会按扩展名硬走 PNG 解码从而误判失败（这些模板图一直没有缩略图）。
    let img = image::ImageReader::open(path)
        .map_err(|e| HcError::Invalid(format!("打开图片失败 {}: {e}", path.display())))?
        .with_guessed_format()
        .map_err(|e| HcError::Invalid(format!("识别图片格式失败 {}: {e}", path.display())))?
        .decode()
        .map_err(|e| HcError::Invalid(format!("解码图片失败 {}: {e}", path.display())))?;
    let rgb = img.to_rgb8();
    let small = shrink_rgb(rgb, max_w);
    let (ow, oh) = small.dimensions();
    if rgb_image_blank_kind(&small).is_some() {
        return Err(HcError::Invalid("图片全黑/全白，不生成缩略图".into()));
    }
    write_jpeg_atomic(&small, out, 82)?;
    Ok(ThumbInfo {
        width: ow,
        height: oh,
        used_ms: 0,
        pts_ms: 0,
    })
}

/// T01 校验已有缩略图是否可用（存在、大小合理、可解码、非全黑/全白）。只用于后台 worker。
pub fn thumb_is_usable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let len = meta.len();
    if !(1024..=2 * 1024 * 1024).contains(&len) {
        return false;
    }
    let p = path.to_path_buf();
    let decoded = std::panic::catch_unwind(move || image::open(&p).ok().map(|i| i.to_rgb8()));
    let Ok(Some(rgb)) = decoded else {
        return false;
    };
    let (w, h) = rgb.dimensions();
    if w < 32 || h < 18 {
        return false;
    }
    rgb_image_blank_kind(&rgb).is_none()
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop();
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

/// 初始化握手回传：`(时长 ms, 帧宽, 帧高, 管线名)` 或错误文本。
type InitResult = std::result::Result<(i64, u32, u32, &'static str), String>;

fn decode_thread(
    path: String,
    shared: Arc<Shared>,
    ctrl: Arc<Ctrl>,
    init_tx: SyncSender<InitResult>,
) {
    let mut dec = match VideoDecoder::open(&path, shared.pool.clone()) {
        Ok(d) => d,
        Err(e) => {
            let _ = init_tx.send(Err(e));
            return;
        }
    };
    let _ = init_tx.send(Ok((dec.duration_ms, dec.w, dec.h, dec.pipeline)));

    let mut pending: Option<VideoFrame> = None;
    let mut eos = false;
    let mut first = true;
    let mut ended_reported = false;
    let mut base_pts: i64 = 0; // 播放时钟的媒体起点（ms）
    let mut start: Option<Instant> = None; // Some = 时钟在走
                                           // 精确 seek：MF 的 SetCurrentPosition 落到目标之前的关键帧，后面从关键帧起顺次解码；
                                           // 这里把 pts 还不到目标值的帧静音快进丢弃，直到踩到目标帧才开始按实时钟发布。
    let mut skip_until: i64 = 0;

    loop {
        let loop_flag;
        {
            let mut st = ctrl.lock();
            if st.stop {
                break;
            }
            if let Some(ms) = st.seek.take() {
                let ms = ms.clamp(0, dec.duration_ms.max(0));
                if let Err(e) = dec.seek(ms) {
                    shared.push_event(MediaEvent::Error(e));
                }
                pending = None;
                if let Ok(mut g) = shared.frame.lock() {
                    *g = None;
                }
                base_pts = ms;
                skip_until = ms;
                shared.position_ms.store(ms, Ordering::SeqCst);
                eos = false;
                first = true;
                ended_reported = false;
                start = if st.playing {
                    Some(Instant::now())
                } else {
                    None
                };
            }
            if st.playing && ended_reported && eos {
                // 播完后再次按播放 → 从头来
                if let Err(e) = dec.seek(0) {
                    shared.push_event(MediaEvent::Error(e));
                }
                pending = None;
                if let Ok(mut g) = shared.frame.lock() {
                    *g = None;
                }
                base_pts = 0;
                skip_until = 0;
                eos = false;
                first = true;
                ended_reported = false;
                start = Some(Instant::now());
            }
            if st.playing {
                if start.is_none() {
                    start = Some(Instant::now());
                }
            } else if let Some(s) = start.take() {
                base_pts += s.elapsed().as_millis() as i64;
            }
            loop_flag = st.loop_;
            if !st.playing {
                let _ = ctrl.cv.wait_timeout(st, Duration::from_millis(50));
                continue;
            }
        }

        // 1) 备好待播帧
        if pending.is_none() {
            if eos {
                if loop_flag {
                    if let Err(e) = dec.seek(0) {
                        shared.push_event(MediaEvent::Error(e));
                    }
                    if let Ok(mut g) = shared.frame.lock() {
                        *g = None;
                    }
                    base_pts = 0;
                    skip_until = 0;
                    start = Some(Instant::now());
                    eos = false;
                    first = true;
                    ended_reported = false;
                    continue;
                }
                if !ended_reported {
                    ended_reported = true;
                    shared.position_ms.store(dec.duration_ms, Ordering::SeqCst);
                    shared.push_event(MediaEvent::Ended);
                }
                let mut st = ctrl.lock();
                st.playing = false;
                base_pts = dec.duration_ms;
                skip_until = 0;
                continue;
            }
            match dec.next_frame() {
                Ok(Some(f)) => {
                    if skip_until > 0 {
                        if f.pts_ms + 20 < skip_until {
                            // 关键帧快进段：丢弃并继续读；顺带响应 暂停/停止/新 seek
                            let cancel = {
                                let st = ctrl.lock();
                                st.stop || st.seek.is_some() || !st.playing
                            };
                            if cancel {
                                continue;
                            }
                            continue;
                        }
                        // 踩到目标帧：时钟以这一帧为起点重新对时
                        skip_until = 0;
                        base_pts = f.pts_ms;
                        start = Some(Instant::now());
                    }
                    pending = Some(f);
                }
                Ok(None) => {
                    eos = true;
                    continue;
                }
                Err(e) => {
                    shared.push_event(MediaEvent::Error(e));
                    eos = true;
                    continue;
                }
            }
        }
        let started = start.unwrap_or_else(Instant::now);

        // 2) 按 pts 定时发布
        let Some(f_ref) = pending.as_ref() else {
            continue;
        };
        let now_media = base_pts + started.elapsed().as_millis() as i64;
        if now_media < f_ref.pts_ms {
            let wait = (f_ref.pts_ms - now_media).clamp(1, 8) as u64;
            std::thread::sleep(Duration::from_millis(wait));
            continue;
        }
        let Some(f) = pending.take() else {
            continue;
        };
        shared.position_ms.store(f.pts_ms, Ordering::SeqCst);
        if first {
            first = false;
            shared.push_event(MediaEvent::FirstFrame);
        }
        if let Ok(mut g) = shared.frame.lock() {
            *g = Some(f);
        }
    }
    if let Ok(mut g) = shared.frame.lock() {
        *g = None;
    }
}

#[cfg(test)]
mod thumb_tests {
    use super::*;

    #[test]
    fn blank_frame_detection() {
        let black = VideoFrame {
            w: 16,
            h: 16,
            data: vec![0u8; 16 * 16 * 4],
            pts_ms: 0,
            pool: None,
        };
        assert_eq!(frame_blank_kind(&black), Some("black"));
        let mut colored = vec![0u8; 16 * 16 * 4];
        for px in colored.chunks_exact_mut(4) {
            px[0] = 20;
            px[1] = 180;
            px[2] = 30;
            px[3] = 255;
        }
        let f = VideoFrame {
            w: 16,
            h: 16,
            data: colored,
            pts_ms: 1200,
            pool: None,
        };
        assert_eq!(frame_blank_kind(&f), None);
        assert_eq!(f.pts_ms, 1200);
    }

    /// D4（2026-12-25）：copy_bgra 写进调用方缓冲（同尺寸原地复用、缓冲不足报错）；
    /// VideoFrame drop 后把缓冲还回池（上限 3 块）。
    #[test]
    fn d4_copy_bgra_reuses_buffer_and_frame_returns_buffer_to_pool() {
        // 2×2，stride=16（每行 8 有效 + 8 填充）
        let mut src = [0u8; 32];
        for y in 0..2usize {
            for x in 0..2usize {
                let i = y * 16 + x * 4;
                src[i..i + 4].copy_from_slice(&[10 + y as u8, 20, 30, 0]);
            }
        }
        let mut buf: Vec<u8> = Vec::new();
        copy_bgra(src.as_ptr(), src.len(), 2, 2, 16, &mut buf).unwrap();
        assert_eq!(buf.len(), 16);
        assert_eq!(&buf[0..4], &[10, 20, 30, 255], "alpha 应置 255");
        assert_eq!(&buf[8..12], &[11, 20, 30, 255], "第 2 行");
        let p0 = buf.as_ptr();
        // 复用：同尺寸再写一帧不重新分配（指针不变）
        copy_bgra(src.as_ptr(), src.len(), 2, 2, 16, &mut buf).unwrap();
        assert_eq!(buf.as_ptr(), p0, "同尺寸应原地复用缓冲，不再每帧 8MB 分配");
        // 负 stride：行序翻转（第 0 行取源第 1 行）
        copy_bgra(src.as_ptr(), src.len(), 2, 2, -16, &mut buf).unwrap();
        assert_eq!(&buf[0..4], &[11, 20, 30, 255], "负 stride 应翻转行序");
        // 缓冲不足要报错
        assert!(copy_bgra(src.as_ptr(), 4, 2, 2, 16, &mut buf).is_err());

        // Drop 回池 + 池上限 3
        let pool: FramePool = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        drop(VideoFrame {
            w: 2,
            h: 2,
            data: buf,
            pts_ms: 0,
            pool: Some(pool.clone()),
        });
        assert_eq!(pool.lock().unwrap().len(), 1, "帧释放后缓冲应还回池");
        for _ in 0..5 {
            drop(VideoFrame {
                w: 2,
                h: 2,
                data: vec![0u8; 16],
                pts_ms: 0,
                pool: Some(pool.clone()),
            });
        }
        assert_eq!(pool.lock().unwrap().len(), 3, "池上限 3 块");
    }

    #[test]
    fn ffmpeg_fallback_filter_escapes_comma_and_caps_width() {
        // 视频抓帧兜底：ffmpeg 滤镜 min(640\,iw) 的逗号必须转义，否则筛选器解析失败。
        assert_eq!(ffmpeg_scale_filter(640), "scale=min(640\\,iw):-2");
        let cands = ffmpeg_candidates();
        assert!(cands
            .iter()
            .any(|p| p.ends_with("ffmpeg.exe") || p.ends_with("ffmpeg")));
    }

    #[test]
    fn ffmpeg_black_check_rejects_pure_black_but_keeps_dark_flame_frame() {
        let mut all_black = image::RgbImage::new(64, 36);
        assert!(ffmpeg_frame_too_black(&all_black));
        // 暗场+右下角一小簇火焰（对应 1753549068593.mp4 这类视频）：不能被当纯黑丢弃。
        for y in 24..32 {
            for x in 48..56 {
                all_black.put_pixel(x, y, image::Rgb([240, 120, 20]));
            }
        }
        assert!(!ffmpeg_frame_too_black(&all_black));
    }
}
