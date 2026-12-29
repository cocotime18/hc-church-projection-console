//! hc-media 真实解码测试（P5-10）：用工程自带 `assets/bg.mp4` 与 `data/media/**/*.mp3` 解码/播放。
//! 需要 Windows 自带 MF 解码器与一个播放设备（本机有）；无声测试：音频用例一律 muted，避免测试时突然出声。

use hc_media::{AudioPlayer, MediaEvent, VideoPlayer};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn project_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn wait_until<F: FnMut() -> bool>(mut f: F, timeout: Duration) -> bool {
    let t = Instant::now();
    while t.elapsed() < timeout {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

fn find_mp3() -> Option<PathBuf> {
    let dir = project_root().join("data/media");
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("mp3"))
                .unwrap_or(false)
            {
                return Some(p);
            }
        }
    }
    None
}

fn write_wav(path: &Path, ms: u32) {
    let rate = 48_000u32;
    let channels = 2u16;
    let frames = rate * ms / 1000;
    let data_len = frames * channels as u32 * 2;
    let mut f = File::create(path).unwrap();
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_len).to_le_bytes()).unwrap();
    f.write_all(b"WAVEfmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
    f.write_all(&channels.to_le_bytes()).unwrap();
    f.write_all(&rate.to_le_bytes()).unwrap();
    f.write_all(&(rate * channels as u32 * 2).to_le_bytes())
        .unwrap();
    f.write_all(&(channels * 2).to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&data_len.to_le_bytes()).unwrap();
    // 静音（只验解码/回放/结束事件，不验音色）
    let silence = vec![0u8; data_len as usize];
    f.write_all(&silence).unwrap();
}

#[test]
fn video_plays_real_mp4_first_frame_seek_pause_and_loop() {
    let mp4 = project_root().join("assets/bg.mp4");
    if !mp4.is_file() {
        eprintln!("skip: optional local video fixture assets/bg.mp4 not present");
        return;
    }
    let t_open = Instant::now();
    let p = VideoPlayer::open(&mp4).expect("打开 bg.mp4");
    assert!(
        t_open.elapsed() < Duration::from_secs(3),
        "open 握手过慢: {:?}",
        t_open.elapsed()
    );
    // P6-2：DXVA/D3D11 管线优先（本机 GPU 可用 → "dxva"，帧由 GPU 缩到 ≤1280 宽）；无硬件时回退 "soft"
    let pipeline = p.pipeline();
    eprintln!(
        "[media] bg.mp4 解码管线: {pipeline}，帧 {}×{}",
        p.width(),
        p.height()
    );
    assert!(matches!(pipeline, "dxva" | "soft"), "pipeline={pipeline}");
    assert!(p.width() >= 1280 && p.width() <= 1920, "w={}", p.width());
    assert!(p.height() >= 720 && p.height() <= 1088, "h={}", p.height());
    if pipeline == "dxva" {
        assert!(
            p.width() <= 1280 && p.height() <= 720,
            "DXVA 管线应把 1920×1080 缩到 ≤1280×720：{}×{}",
            p.width(),
            p.height()
        );
    }
    assert!(
        (p.duration_ms() - 20_000).abs() < 1500,
        "时长应约 20s，实际 {}",
        p.duration_ms()
    );
    assert!(!p.is_playing());

    // 首帧 ≤ 2s
    let t0 = Instant::now();
    p.set_loop(true);
    p.play();
    let mut first = None;
    let got = wait_until(
        || match p.take_frame() {
            Some(f) => {
                first = Some(f);
                true
            }
            None => false,
        },
        Duration::from_secs(5),
    );
    assert!(got, "5s 内应出首帧");
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "首帧应 ≤200ms 量级（实测 {:?}）",
        t0.elapsed()
    );
    let f = first.unwrap();
    assert!(
        f.w >= 1280 && f.w <= 1920 && f.h >= 720 && f.h <= 1088,
        "帧尺寸 {}×{}",
        f.w,
        f.h
    );
    assert_eq!(f.data.len(), (f.w * f.h * 4) as usize);
    assert!(
        f.data.chunks_exact(4).all(|px| px[3] == 255),
        "alpha 应统一 255"
    );
    assert!(
        f.data
            .chunks_exact(4)
            .any(|px| px[0] > 16 || px[1] > 16 || px[2] > 16),
        "首帧不该全黑"
    );
    let mut saw_first = false;
    while let Some(ev) = p.poll() {
        if ev == MediaEvent::FirstFrame {
            saw_first = true;
        }
    }
    assert!(saw_first, "应收到 FirstFrame 事件");

    // 播放推进：1.2s 内位置前进 ≥ 500ms
    let pos0 = p.position_ms();
    assert!(
        wait_until(|| p.position_ms() >= pos0 + 500, Duration::from_secs(3)),
        "播放位置应前进（{} → {}）",
        pos0,
        p.position_ms()
    );

    // seek 到 5s：出帧 pts ≥ 5000 且位置跟着走
    p.seek(5000);
    assert!(
        wait_until(
            || matches!(p.take_frame(), Some(f) if f.pts_ms >= 5000),
            Duration::from_secs(10)
        ),
        "seek(5000) 后应出 pts≥5000 的帧（pos={}）",
        p.position_ms()
    );
    let pos_s = p.position_ms();
    assert!(pos_s >= 5000, "seek 后位置 {} 应 ≥5000", pos_s);
    assert!(pos_s < 6300, "seek 后位置 {} 不应跑太远", pos_s);

    // 暂停：位置定住
    p.pause();
    assert!(!p.is_playing());
    std::thread::sleep(Duration::from_millis(120));
    let a = p.position_ms();
    std::thread::sleep(Duration::from_millis(350));
    let b = p.position_ms();
    assert_eq!(a, b, "暂停期间位置不应变化");
    // 恢复后继续走
    p.play();
    assert!(wait_until(|| p.position_ms() > b, Duration::from_secs(2)));

    // 循环：让它自然播到片尾（bg.mp4 关键帧稀疏，跳片尾要快进解码整段，所以直接等它播完），
    // 到 19s 之后应自动绕回片头继续播（位置 < 2s 且仍在播）
    // debug 构建下 1080p 软解+拷贝跟不上 25fps（真实播放比实时慢），给足等待时间
    let saw_tail = wait_until(|| p.position_ms() >= 19_000, Duration::from_secs(60));
    assert!(saw_tail, "60s 内应播到片尾附近（pos={}）", p.position_ms());
    let wrapped = wait_until(
        || p.position_ms() < 2000 && p.position_ms() > 0,
        Duration::from_secs(15),
    );
    assert!(wrapped, "循环应绕回片头（pos={}）", p.position_ms());
    assert!(p.is_playing());
    p.stop();
}

#[test]
fn video_open_rejects_file_without_video_stream() {
    let Some(mp3) = find_mp3() else {
        eprintln!("跳过：data/media 下没有 mp3 夹具");
        return;
    };
    let err = match VideoPlayer::open(&mp3) {
        Ok(_) => panic!("mp3 不应能当视频打开"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("视频流") || err.contains("MFCreateSourceReaderFromURL"),
        "错误信息应可读: {err}"
    );
}

#[test]
fn audio_plays_real_mp3_advances_pauses_and_seeks() {
    let Some(mp3) = find_mp3() else {
        eprintln!("跳过：data/media 下没有 mp3 夹具");
        return;
    };
    let a = AudioPlayer::open(&mp3).expect("打开 mp3");
    assert!(
        a.duration_ms() > 60_000,
        "mp3 时长应 >60s，实际 {}",
        a.duration_ms()
    );
    assert!(
        (8_000..=192_000).contains(&a.sample_rate()),
        "WASAPI 共享模式混音速率应在合法范围，实际 {}",
        a.sample_rate()
    );
    assert!(a.channels() >= 1);
    a.set_muted(true); // 测试不出声
    a.play();
    assert!(
        wait_until(|| a.position_ms() >= 400, Duration::from_secs(4)),
        "4s 内位置应前进 ≥400ms（pos={}）",
        a.position_ms()
    );
    // 暂停：位置冻结（position 以“写入设备的帧数”计，暂停即停写）
    a.pause();
    std::thread::sleep(Duration::from_millis(120));
    let p1 = a.position_ms();
    std::thread::sleep(Duration::from_millis(350));
    let p2 = a.position_ms();
    assert_eq!(p1, p2, "暂停期间位置不应变化");
    // 恢复 + 拖动
    a.play();
    assert!(wait_until(|| a.position_ms() > p2, Duration::from_secs(2)));
    a.seek(60_000);
    assert!(
        wait_until(
            || a.position_ms() >= 60_000 && a.position_ms() < 66_000,
            Duration::from_secs(3)
        ),
        "seek(60s) 后位置应落在 60s 附近，实际 {}",
        a.position_ms()
    );
    // 音量/静音接口不崩
    a.set_muted(false);
    a.set_volume(0.0);
    a.set_volume(1.0);
    a.set_muted(true);
    a.set_loop(true);
    a.set_loop(false);
    a.stop();
}

#[test]
fn audio_wav_plays_to_end_and_emits_ended() {
    let wav = std::env::temp_dir().join(format!("hc-media-test-{}.wav", std::process::id()));
    write_wav(&wav, 400);
    let a = AudioPlayer::open(&wav).expect("打开 wav");
    assert!(
        (a.duration_ms() - 400).abs() <= 15,
        "wav 时长应约 400ms，实际 {}",
        a.duration_ms()
    );
    assert!(
        (8_000..=192_000).contains(&a.sample_rate()),
        "混音速率应在合法范围，实际 {}",
        a.sample_rate()
    );
    assert!(a.channels() >= 1 && (a.bits() == 16 || a.bits() == 32));
    a.set_muted(true);
    a.play();
    let t0 = Instant::now();
    let mut ended = false;
    let ok = wait_until(
        || {
            while let Some(ev) = a.poll() {
                if ev == MediaEvent::Ended {
                    ended = true;
                    return true;
                }
            }
            false
        },
        Duration::from_secs(4),
    );
    assert!(ok && ended, "0.4s wav 应在 4s 内播完并给 Ended");
    assert!(t0.elapsed() >= Duration::from_millis(300), "不应瞬间就播完");
    assert!(!a.is_playing(), "播完后应自动停止");
    assert_eq!(a.position_ms(), a.duration_ms());
    // 播完后再次 play：从头重播
    a.set_loop(false);
    a.play();
    assert!(wait_until(|| a.is_playing(), Duration::from_secs(1)));
    assert!(
        wait_until(
            || a.position_ms() > 0 && a.position_ms() < a.duration_ms(),
            Duration::from_secs(2)
        ),
        "重播应从 0 起（pos={}）",
        a.position_ms()
    );
    a.stop();
    let _ = std::fs::remove_file(&wav);
}
