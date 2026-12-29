//! `BgmPlayer` 真实回放集成测试（P6-3）：用临时生成的静音 wav（48k/16bit/立体声），
//! 验证音量/闪避读值、暂停冻结、seek、停止归零、播完 Ended 再重播、智能暂停停止保持与手动恢复。

use hc_media::{BgmPlayer, BgmSmartMode, BgmTrack, MediaEvent};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hc-media-bgm-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 写一个 48kHz/16bit/立体声静音 wav（只验解码/回放/事件，不验音色）。
fn write_silent_wav(path: &Path, ms: u32) {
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
    f.write_all(&vec![0u8; data_len as usize]).unwrap();
}

fn track(title: &str, path: &Path) -> BgmTrack {
    BgmTrack {
        title: title.into(),
        src: path.to_string_lossy().to_string(),
    }
}

#[test]
fn bgm_player_plays_list_ducks_pauses_and_stops() {
    let dir = temp_dir("play");
    let w1 = dir.join("one.wav");
    let w2 = dir.join("two.wav");
    write_silent_wav(&w1, 1500);
    write_silent_wav(&w2, 400);

    let mut b = BgmPlayer::new();
    b.set_playlist(vec![track("测试一", &w1), track("测试二", &w2)]);
    assert_eq!(b.tracks().len(), 2);
    assert_eq!(b.index(), -1);

    // 起播第 0 首
    b.play_index(0).expect("播放 wav1");
    assert_eq!(b.index(), 0);
    assert_eq!(b.current_track().unwrap().title, "测试一");
    assert!(b.is_playing());
    assert!(
        (b.duration_ms() - 1500).abs() <= 100,
        "dur={}",
        b.duration_ms()
    );
    assert!(
        wait_until(|| b.position_ms() >= 300, Duration::from_secs(4)),
        "位置应推进到 ≥300ms，实际 {}",
        b.position_ms()
    );

    // 默认：基准 0.8，未闪避
    let st = b.state();
    assert!(st.playing && !st.ducked);
    assert!((st.volume - 0.8).abs() < 1e-6 && (st.effective_volume - 0.8).abs() < 1e-6);
    assert!(st.position_ms >= 300 && st.duration_ms > 1000);

    // 智能闪避：Duck 模式 + 讲话 → min(基准, duckLevel%)
    b.set_smart_mode(BgmSmartMode::Duck);
    assert!(!b.ducked(), "没讲话不该闪避");
    b.set_speaking(true);
    b.tick(260);
    assert!(b.ducked());
    assert!((b.effective_volume() - 0.7).abs() < 1e-6);
    assert!(b.state().ducked);
    b.set_volume(1.0);
    assert!((b.effective_volume() - 0.7).abs() < 1e-6, "取 min：不放大");
    b.set_duck_level(30.0);
    assert!((b.effective_volume() - 0.3).abs() < 1e-6);
    b.set_speaking(false);
    b.tick(1100);
    assert!(!b.ducked());
    assert!(
        (b.effective_volume() - 1.0).abs() < 1e-6,
        "讲完恢复基准音量"
    );
    b.set_smart_mode(BgmSmartMode::None);

    // 暂停 → 位置冻结
    b.pause();
    assert!(!b.is_playing());
    std::thread::sleep(Duration::from_millis(80));
    let p1 = b.position_ms();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(b.position_ms(), p1, "暂停期间位置应冻结");
    assert!(p1 < 1500, "暂停时还没播完");

    // 继续播放 → 位置继续推进
    b.play().unwrap();
    assert!(b.is_playing());
    assert!(
        wait_until(|| b.position_ms() > p1 + 80, Duration::from_secs(3)),
        "继续后位置应推进（p1={p1}，now={}）",
        b.position_ms()
    );

    // seek 到 1000ms 附近
    b.seek(1000);
    assert!(
        wait_until(
            || (950..=1400).contains(&b.position_ms()),
            Duration::from_secs(3)
        ),
        "seek(1000) 后位置应在 1000 附近，实际 {}",
        b.position_ms()
    );

    // 停止（暂停 + 归零）：位置回到 0 且不再播放
    b.stop();
    assert!(!b.is_playing());
    assert!(
        wait_until(|| b.position_ms() == 0, Duration::from_secs(2)),
        "stop 后位置应归零（暂停时 seek 也要生效），实际 {}",
        b.position_ms()
    );

    // 再播：从 0 开始
    b.play().unwrap();
    assert!(b.is_playing());
    assert!(
        wait_until(
            || (1..=500).contains(&b.position_ms()),
            Duration::from_secs(3)
        ),
        "重播应从 0 起，实际 {}",
        b.position_ms()
    );

    // 列表没变（同位置同 src）→ set_playlist 不打断当前播放
    b.set_playlist(vec![track("测试一", &w1), track("测试二", &w2)]);
    assert_eq!(b.index(), 0);
    assert!(b.is_playing(), "同列表更新不应停掉当前曲");

    // 列表换掉当前曲 → 停播并回到未选曲
    b.set_playlist(vec![track("测试二", &w2)]);
    assert_eq!(b.index(), -1);
    assert!(!b.is_playing());
    assert!(!b.state().playing);

    // 点同一首 = 从头重播（旧 playBgmAt → startBgm）
    b.set_playlist(vec![track("测试一", &w1), track("测试二", &w2)]);
    b.play_index(1).expect("播放 wav2");
    assert!(
        wait_until(|| b.position_ms() >= 50, Duration::from_secs(3)),
        "wav2 应开播"
    );
    // 列表点击同一首：立即从头（位置回落到小值），仍在播
    b.play_index(1).unwrap();
    assert!(b.is_playing());
    assert!(
        wait_until(|| b.position_ms() < 300, Duration::from_secs(2)),
        "重点同一首应从头播，实际 {}",
        b.position_ms()
    );

    // 400ms 的 wav2 自然播完：Ended 事件 + 自动停住（不自动下一首）
    let mut ended = false;
    let ok = wait_until(
        || {
            while let Some(ev) = b.poll() {
                if ev == MediaEvent::Ended {
                    ended = true;
                }
            }
            ended
        },
        Duration::from_secs(5),
    );
    assert!(ok, "wav2 应在 5s 内播完并发 Ended");
    assert!(!b.is_playing(), "播完应停住");
    assert_eq!(b.index(), 1, "停在原曲，不自动切下一首");
    let st = b.state();
    assert!(!st.playing);
    assert!((st.position_ms - st.duration_ms).abs() <= 120, "st={st:?}");

    // 播完后再按播放 → 从头重播
    b.play().unwrap();
    assert!(b.is_playing());
    assert!(
        wait_until(
            || (1..=350).contains(&b.position_ms()),
            Duration::from_secs(3)
        ),
        "播完后 play 应从头来，实际 {}",
        b.position_ms()
    );
}

#[test]
fn bgm_smart_pause_holds_stopped_until_manual_play() {
    let dir = temp_dir("pause");
    let w = dir.join("long.wav");
    write_silent_wav(&w, 3000);

    let mut b = BgmPlayer::new();
    b.set_playlist(vec![track("长曲", &w)]);
    b.play_index(0).unwrap();
    assert!(b.is_playing());

    // Pause 模式：讲话 → 自动暂停；讲完 → 保持停止，不自动恢复（2026-12-28 用户要求）
    b.set_smart_mode(BgmSmartMode::Pause);
    b.set_speaking(true);
    assert!(!b.is_playing(), "讲话中应自动暂停");
    assert!(b.holding(), "智能暂停应挂起");
    std::thread::sleep(Duration::from_millis(60));
    b.set_speaking(false);
    assert!(!b.is_playing(), "讲完保持停止，不自动恢复");
    assert!(b.holding(), "停话后仍保持挂起，等用户手动播放");

    // 讲话中手动点播放：会播（清挂起）；讲话结束不再受影响
    b.set_speaking(true);
    assert!(!b.is_playing());
    b.play().unwrap();
    assert!(b.is_playing(), "手动播放应能打断智能暂停挂起");
    assert!(!b.holding(), "手动播放清挂起标记");
    b.set_speaking(false);
    assert!(b.is_playing(), "讲完后保持播放");

    // 讲话中切到别的模式：清挂起标记但不自动续播，需用户手动播放
    b.set_speaking(true);
    assert!(!b.is_playing());
    assert!(b.holding());
    b.set_smart_mode(BgmSmartMode::None);
    assert!(!b.is_playing(), "切模式只清挂起，不自动续播");
    assert!(!b.holding(), "切模式应清挂起标记");

    // 用户自己暂停后再讲话/讲完：不能替用户恢复播放
    b.set_smart_mode(BgmSmartMode::Pause);
    b.pause();
    assert!(!b.is_playing());
    b.set_speaking(true);
    assert!(!b.is_playing());
    b.set_speaking(false);
    assert!(!b.is_playing(), "非挂起导致的暂停不应被自动恢复");

    // 手动播放 + Duck 模式讲话中改音量：有效音量变化、播放不中断
    b.play().unwrap();
    b.set_smart_mode(BgmSmartMode::Duck);
    b.set_speaking(true);
    b.tick(260);
    assert!(b.is_playing());
    assert!(b.ducked());
    assert!((b.effective_volume() - 0.7).abs() < 1e-6);
    b.set_speaking(false);
    b.tick(1100);
    assert!((b.effective_volume() - 0.8).abs() < 1e-6);
    assert!(!b.ducked());
}
