//! 视频解码帧率基准（P5-11）：实测 `VideoPlayer` 播放本地视频时的出帧率（能否跑满源帧率）。
//!
//! 用法：`cargo run --release -p hc-media --example video_bench -- [视频路径] [秒数]`
//! 默认：仓库 `assets/bg.mp4`，播放 6 秒。按 2ms 轮询 `take_frame()` 计帧（与投影窗主循环同口径）。

use hc_media::{MediaEvent, VideoPlayer};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/bg.mp4"));
    let secs: f64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(6.0);

    let p = match VideoPlayer::open(&path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("打开失败 {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    println!("文件: {}", path.display());
    println!("管线: {}（帧 {}×{}）", p.pipeline(), p.width(), p.height());
    println!("时长: {} ms", p.duration_ms());
    p.set_loop(true);
    p.play();

    let start = Instant::now();
    let limit = Duration::from_secs_f64(secs);
    let mut frames: u64 = 0;
    let mut bytes: u64 = 0;
    let mut first_ms: Option<u128> = None;
    let mut max_gap_ms: u128 = 0;
    let mut last_frame_at = start;
    while start.elapsed() < limit {
        if let Some(f) = p.take_frame() {
            let now = Instant::now();
            if first_ms.is_none() {
                first_ms = Some(now.duration_since(start).as_millis());
            } else {
                max_gap_ms = max_gap_ms.max(now.duration_since(last_frame_at).as_millis());
            }
            last_frame_at = now;
            frames += 1;
            bytes += f.data.len() as u64;
        }
        while let Some(ev) = p.poll() {
            if let MediaEvent::Error(e) = ev {
                eprintln!("播放错误: {e}");
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let el = start.elapsed().as_secs_f64();
    println!("首帧: {} ms", first_ms.unwrap_or(0));
    println!(
        "{el:.2} 秒收到 {frames} 帧 → {:.1} fps（最大帧间隔 {max_gap_ms} ms，平均 {:.1} MB/s）",
        frames as f64 / el,
        bytes as f64 / el / 1e6
    );
}
