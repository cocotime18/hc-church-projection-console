//! 金图对拍（docs/01 P3-7、docs/05 §10）。
//!
//! 6 张基准图存 `tests/golden/stage/`（1920×1080 PNG）：
//! ① 诗歌封面 ② 诗歌正文多行 ③ text 带图片块 ④ 经文 ⑤ 倒计时 ⑥ 通知 + 时钟。
//! 更新金图（改渲染后人工确认）：`$env:HC_BLESS=1; cargo test -p hc-stage --test golden`。
//! 阈值（docs/05 §10）：全图平均亮度差 ≤ 1%；文字包围盒内像素差 ≤ 2%。

use hc_model::notice::NOTICE_TTL_MS;
use hc_model::{Block, ItemKind, NoticeState, Plan, PlanItem};
use hc_stage::draw::{self, VideoFrames};
use hc_stage::{build_doc, BgraBitmap, RenderDoc, StageRenderer};
use std::path::{Path, PathBuf};

const W: u32 = 1920;
const H: u32 = 1080;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn fixtures_dir() -> PathBuf {
    root().join("tests/fixtures/old-data")
}
fn assets_dir() -> PathBuf {
    root().join("assets")
}
fn golden_dir() -> PathBuf {
    root().join("tests/golden/stage")
}

fn load_plan() -> Plan {
    let raw = std::fs::read(fixtures_dir().join("plan.json")).unwrap();
    Plan::load_bytes(&raw).unwrap()
}

fn bible_item() -> PlanItem {
    let mut it = PlanItem::new(ItemKind::Bible, "约翰福音 3:16");
    it.set(
        "lines",
        serde_json::json!([
            "神爱世人，甚至将他的独生子赐给他们，叫一切信他的，不至灭亡，反得永生。"
        ]),
    );
    it
}

fn countdown_item() -> PlanItem {
    let mut it = PlanItem::new(ItemKind::Countdown, "倒计时");
    it.set("secs", 600);
    it.set("lines", serde_json::json!([]));
    it
}

/// 6 个基准场景（名称, 文档）。
fn cases() -> Vec<(&'static str, RenderDoc)> {
    let plan = load_plan();
    let poem_idx = plan
        .items
        .iter()
        .position(|i| i.kind() == ItemKind::Poem)
        .unwrap();
    let text_idx = 0usize; // 「示例教会」第 0 页：整页图片块

    // ⑥ 通知 + 时钟：诗歌正文页 + 右上角 clock 块 + 底部跑马灯（固定时间，可复现）
    let fixed_now: i64 = 1_700_000_000_000;
    let mut notice_doc = build_doc(&plan, poem_idx, 1, fixed_now);
    notice_doc.blocks = vec![Block::from_value(serde_json::json!({
        "type": "clock", "x": 66, "y": 4, "w": 28, "fs": 3.2, "color": "#ffffff",
        "align": "right", "shadow": "false"
    }))
    .unwrap()];
    notice_doc.now_ms = fixed_now;
    notice_doc.notice = Some(NoticeState {
        text: "请浙C·C12345车主挪车下！聚会马上开始".into(),
        // 已播放 5 秒 → 文字在屏幕中段
        until_ms: fixed_now + NOTICE_TTL_MS - 5_000,
    });

    let mut bp = Plan::default();
    bp.items.push(bible_item());
    let bible_doc = build_doc(&bp, 0, 0, 0);
    let mut cp = Plan::default();
    cp.items.push(countdown_item());
    let cd_doc = build_doc(&cp, 0, 0, 0);

    vec![
        ("01-poem-cover", build_doc(&plan, poem_idx, 0, 0)),
        ("02-poem-lyric", build_doc(&plan, poem_idx, 1, 0)),
        ("03-text-image-block", build_doc(&plan, text_idx, 0, 0)),
        ("04-bible", bible_doc),
        ("05-countdown", cd_doc),
        ("06-notice-clock", notice_doc),
    ]
}

fn render(fonts: &hc_stage::FontRegistry, doc: &RenderDoc) -> BgraBitmap {
    draw::render_bitmap(
        fonts,
        doc,
        W,
        H,
        Some(&assets_dir()),
        VideoFrames::default(),
    )
    .unwrap()
}

fn to_rgba(bmp: &BgraBitmap) -> Vec<u8> {
    let mut out = vec![0u8; bmp.data.len()];
    for (src, dst) in bmp.data.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    out
}

fn save_png(path: &Path, bmp: &BgraBitmap) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    image::save_buffer(
        path,
        &to_rgba(bmp),
        bmp.w,
        bmp.h,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
}

fn load_png(path: &Path) -> (Vec<u8>, u32, u32) {
    let img = image::open(path).unwrap().to_rgba8();
    let (w, h) = (img.width(), img.height());
    (img.into_raw(), w, h)
}

fn luma(p: &[u8]) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

/// 返回（全图平均亮度差 0..1，文字包围盒内像素差比例 0..1）。
fn diff_stats(ref_rgba: &[u8], cur_rgba: &[u8], w: u32, h: u32) -> (f32, f32) {
    let n = (w * h) as usize;
    assert_eq!(ref_rgba.len(), n * 4);
    assert_eq!(cur_rgba.len(), n * 4);
    let mut sum_ref = 0f64;
    let mut sum_cur = 0f64;
    // 文字包围盒：参考图里亮度 > 48 的像素范围
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for i in 0..n {
        let a = luma(&ref_rgba[i * 4..i * 4 + 4]);
        let b = luma(&cur_rgba[i * 4..i * 4 + 4]);
        sum_ref += a as f64;
        sum_cur += b as f64;
        if a > 48.0 {
            let x = i as u32 % w;
            let y = i as u32 / w;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    let mean_ref = sum_ref / n as f64;
    let mean_cur = sum_cur / n as f64;
    let lum_diff = ((mean_ref - mean_cur).abs() / 255.0) as f32;

    if min_x > max_x {
        return (lum_diff, 0.0);
    }
    let mut total = 0u32;
    let mut bad = 0u32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let i = ((y * w + x) * 4) as usize;
            total += 1;
            let mut max_d = 0i32;
            for c in 0..4 {
                max_d = max_d.max((ref_rgba[i + c] as i32 - cur_rgba[i + c] as i32).abs());
            }
            if max_d > 24 {
                bad += 1;
            }
        }
    }
    (lum_diff, bad as f32 / total.max(1) as f32)
}

#[test]
fn golden_images_match() {
    let renderer = StageRenderer::new().unwrap();
    let bless = std::env::var("HC_BLESS").map(|v| v == "1").unwrap_or(false);
    let dir = golden_dir();
    if !bless && !dir.join("01-poem-cover.png").is_file() {
        eprintln!("skip: optional golden reference images are not bundled in the public repo");
        return;
    }
    let mut blessed = 0;
    for (name, doc) in cases() {
        let cur = render(renderer.fonts(), &doc);
        let path = dir.join(format!("{name}.png"));
        if bless || !path.exists() {
            save_png(&path, &cur);
            blessed += 1;
            continue;
        }
        let (ref_rgba, rw, rh) = load_png(&path);
        assert_eq!((rw, rh), (W, H), "{name} 金图尺寸应为 {W}x{H}");
        let (lum_diff, key_diff) = diff_stats(&ref_rgba, &to_rgba(&cur), W, H);
        assert!(
            lum_diff <= 0.01,
            "{name}: 全图亮度差 {:.4} > 0.01",
            lum_diff
        );
        assert!(
            key_diff <= 0.02,
            "{name}: 文字区像素差 {:.4} > 0.02",
            key_diff
        );
    }
    if blessed > 0 {
        eprintln!("[golden] 生成/覆盖 {blessed} 张金图 → {}", dir.display());
        assert_eq!(blessed, 6, "应生成 6 张金图");
    }
}
