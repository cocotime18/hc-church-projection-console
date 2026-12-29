//! 性能预算（docs/00 §5、docs/01 P3-7）：1080p 单页重绘 ≤ 8 ms（release 下断言，debug 仅打印）。

use hc_model::{ItemKind, Plan};
use hc_stage::draw::{self, BgraBitmap, VideoFrames};
use hc_stage::{build_doc, StageRenderer};
use std::path::PathBuf;
use std::time::Instant;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn redraw_1080p_within_budget() {
    let plan_raw = std::fs::read(root().join("tests/fixtures/old-data/plan.json")).unwrap();
    let plan = Plan::load_bytes(&plan_raw).unwrap();
    let poem_idx = plan
        .items
        .iter()
        .position(|i| i.kind() == ItemKind::Poem)
        .unwrap();
    let doc = build_doc(&plan, poem_idx, 1, 0); // 诗歌正文多行页（典型负载）
    let assets = root().join("assets");
    let r = StageRenderer::new().unwrap();

    // 预热（字体/首次目标创建不计入）
    let _ = draw::render_bitmap(
        r.fonts(),
        &doc,
        1920,
        1080,
        Some(&assets),
        VideoFrames::default(),
    )
    .unwrap();
    let n = 30u32;
    let t0 = Instant::now();
    for _ in 0..n {
        let _ = draw::render_bitmap(
            r.fonts(),
            &doc,
            1920,
            1080,
            Some(&assets),
            VideoFrames::default(),
        )
        .unwrap();
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
    eprintln!("[perf] 1080p 单页平均重绘 {ms:.2} ms（{n} 次）");
    if !cfg!(debug_assertions) {
        assert!(ms <= 8.0, "1080p 单页重绘 {ms:.2} ms 超过 8 ms 预算");
    }
}

/// P5-11：带 1080p 背景视频帧（1920×1088，与 assets/bg.mp4 解码尺寸一致）的整页重绘，
/// 走「持久 D2D 位图 CopyFromMemory 上传 + cover 裁切」热路径，同样 ≤ 8 ms（release 断言）。
#[test]
fn redraw_1080p_with_video_frame_within_budget() {
    let plan_raw = std::fs::read(root().join("tests/fixtures/old-data/plan.json")).unwrap();
    let plan = Plan::load_bytes(&plan_raw).unwrap();
    let poem_idx = plan
        .items
        .iter()
        .position(|i| i.kind() == ItemKind::Poem)
        .unwrap();
    let doc = build_doc(&plan, poem_idx, 1, 0);
    let assets = root().join("assets");
    let r = StageRenderer::new().unwrap();

    // 合成一帧 1920×1088 非纯色画面（渐变，避免压缩/常量填充失真）
    let (fw, fh) = (1920u32, 1088u32);
    let mut data = vec![0u8; (fw * fh * 4) as usize];
    for y in 0..fh {
        for x in 0..fw {
            let i = ((y * fw + x) * 4) as usize;
            data[i] = (x / 8) as u8;
            data[i + 1] = (y / 5) as u8;
            data[i + 2] = ((x + y) / 9) as u8;
            data[i + 3] = 255;
        }
    }
    let frame = BgraBitmap { w: fw, h: fh, data };
    let frames = VideoFrames {
        bg: Some(&frame),
        item: None,
    };
    // 预热（建位图缓存 / 字体）
    let _ = draw::render_bitmap(r.fonts(), &doc, 1920, 1080, Some(&assets), frames).unwrap();
    let n = 30u32;
    let t0 = Instant::now();
    for _ in 0..n {
        let _ = draw::render_bitmap(r.fonts(), &doc, 1920, 1080, Some(&assets), frames).unwrap();
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
    eprintln!("[perf] 1080p 带 1920×1088 背景视频帧平均重绘 {ms:.2} ms（{n} 次）");
    if !cfg!(debug_assertions) {
        assert!(ms <= 8.0, "1080p 带视频帧重绘 {ms:.2} ms 超过 8 ms 预算");
    }
}
