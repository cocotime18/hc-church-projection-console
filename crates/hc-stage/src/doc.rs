//! 舞台文档模型 `RenderDoc` 与 `build_doc`（docs/05 §9，P3-2）。
//!
//! 一页要画的一切都在这：背景、遮罩、正文/标题样式、标题、行、块、倒计时、页脚。
//! 这是纯数据（可 serde），不碰 Win32；后续 `text.rs` / `draw.rs` 只读它。

use hc_model::{build_pages, page_content, ItemKind, NoticeState, Plan, Style};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RenderDoc {
    pub item_index: usize,
    pub page_index: usize,
    pub page_count: usize,
    pub item_type: String,
    pub item_name: String,
    /// cover / lyric / free / other
    pub role: String,
    pub bg: String,
    /// 视频背景的静态海报（旧版 `pageBgThumbs[i] || bgThumb`）：无实时视频帧时兜底绘制（预览/页墙/未播放）。
    #[serde(default)]
    pub bg_poster: String,
    pub bg_color: String,
    /// 整页压暗遮罩 0..1（= style.dim / 100；视频节目为 0）。
    pub dim: f32,
    pub style: Style,
    pub title_style: Style,
    pub title: Option<String>,
    pub lines: Vec<String>,
    pub blocks: Vec<hc_model::Block>,
    /// 叠加图片（旧 pageImages[i]，.ovl 层：压暗之上、文字之下，坐标为舞台百分比）。
    pub images: Vec<hc_model::Block>,
    pub notice: Option<NoticeState>,
    pub countdown_secs: Option<i64>,
    pub meta: String,
    pub pageno: String,
    pub is_video: bool,
    pub is_audio: bool,
    pub video_src: Option<String>,
    pub audio_src: Option<String>,
    /// W9b-2（A1）：节目视频/音频播放选项（6.3 item.loop / item.volume / item.smartDuck 原样；缺省 false / 80 / false）
    #[serde(default)]
    pub media_loop: bool,
    #[serde(default)]
    pub media_volume: Option<f64>,
    #[serde(default)]
    pub media_smart_duck: bool,
    /// 基准字号（cqw，舞台宽的 1%）。
    pub fsr: f32,
    /// 构建该文档时的时间（epoch 毫秒；clock/timer/通知跑马灯/倒计时用）。
    pub now_ms: i64,
}

fn style_of(item: &hc_model::PlanItem, key: &str) -> Style {
    serde_json::from_value(item.get(key).cloned().unwrap_or(serde_json::Value::Null))
        .unwrap_or_else(|_| Style::default_body())
}

fn empty_white_doc(item_idx: usize, page_idx: usize, now_ms: i64) -> RenderDoc {
    // 2026-12-28：新建空场次/无页面时舞台全白底深字（旧默认 bg_color 为空会按黑底渲染）。
    let mut style = Style::default_body();
    style.color = Some("#111111".into());
    style.bg_color = Some("#ffffff".into());
    style.shadow = Some(serde_json::Number::from(0));
    let mut doc = RenderDoc {
        item_index: item_idx,
        page_index: page_idx,
        now_ms,
        bg_color: "#ffffff".into(),
        style: style.clone(),
        title_style: style,
        ..Default::default()
    };
    doc.fsr = 6.56;
    doc
}

/// 由（节目单, 项下标, 页下标）构建当前页舞台文档（docs/05 §9）。
pub fn build_doc(plan: &Plan, item_idx: usize, page_idx: usize, now_ms: i64) -> RenderDoc {
    let Some(item) = plan.item(item_idx) else {
        return empty_white_doc(item_idx, page_idx, now_ms);
    };
    let pages = build_pages(item);
    let Some(page) = pages.get(page_idx) else {
        let mut doc = empty_white_doc(item_idx, page_idx, now_ms);
        doc.item_name = item.name().to_string();
        doc.item_type = item.kind().as_str().to_string();
        return doc;
    };
    let content = page_content(plan, item_idx, page_idx).unwrap_or_default();
    // 背景静态海报：本页显式设了背景 → pageBgThumbs[page]，否则节目级 bgThumb（旧版缩略图口径）
    let page_bg_set = item
        .get_array("pageBgs")
        .and_then(|a| a.get(page_idx))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let page_thumb = item
        .get_array("pageBgThumbs")
        .and_then(|a| a.get(page_idx))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let bg_poster = if page_bg_set && !page_thumb.is_empty() {
        page_thumb
    } else {
        item.get_str("bgThumb").unwrap_or("").trim().to_string()
    };
    let style = style_of(item, "style");
    let title_style = style_of(item, "titleStyle");
    let kind = item.kind();
    let is_video = kind == ItemKind::Video;
    let is_audio = kind == ItemKind::Audio;
    let dim = if is_video {
        0.0
    } else {
        style.dim_or() / 100.0
    };

    let title = if page.role == hc_model::PageRole::Cover && content.blocks.is_empty() {
        if title_style.title_on_or() {
            Some(item.name().to_string())
        } else {
            None
        }
    } else {
        content.title.clone()
    };

    let countdown_secs = if kind == ItemKind::Countdown {
        // P1-6：倒计时节目支持「点击重新计时」——计划里带 cdStart（毫秒时间戳）时按当前时间
        // 实时算剩余秒数（预览与投影同一份 doc，两边自然同步）；没有 cdStart 的旧节目保持静态原样。
        let total = item.get_f64("secs").map(|v| v as i64);
        let start = item.get_f64("cdStart").unwrap_or(0.0);
        match total {
            Some(secs) if start > 0.0 => {
                let elapsed = ((now_ms as f64 - start) / 1000.0).floor() as i64;
                Some((secs - elapsed).max(0))
            }
            other => other,
        }
    } else {
        None
    };

    let src = item.get_str("src").map(str::to_string);
    let images = item
        .get_array("pageImages")
        .and_then(|a| a.get(page_idx))
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| hc_model::Block::from_value(v.clone()))
                .collect()
        })
        .unwrap_or_default();

    RenderDoc {
        item_index: item_idx,
        page_index: page_idx,
        page_count: pages.len(),
        item_type: kind.as_str().to_string(),
        item_name: item.name().to_string(),
        role: page.role.as_str().to_string(),
        bg: content.bg.clone(),
        bg_poster,
        bg_color: content.bg_color.clone().unwrap_or_else(|| "#000000".into()),
        dim,
        fsr: style.fs_or(),
        now_ms,
        style,
        title_style,
        title,
        lines: content.lines,
        blocks: content.blocks,
        images,
        notice: None,
        countdown_secs,
        meta: item.name().to_string(),
        pageno: format!("{}/{}", page_idx + 1, pages.len()),
        is_video,
        is_audio,
        video_src: if is_video { src.clone() } else { None },
        audio_src: if is_audio { src } else { None },
        media_loop: item.get_bool("loop").unwrap_or(false),
        media_volume: item.get_f64("volume"),
        media_smart_duck: item.get_bool("smartDuck").unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture_plan() -> Plan {
        let raw = std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/old-data/plan.json"),
        )
        .unwrap();
        Plan::load_bytes(&raw).unwrap()
    }

    #[test]
    fn poem_cover_and_lyric_docs() {
        let plan = fixture_plan();
        let idx = plan
            .items
            .iter()
            .position(|i| i.kind() == ItemKind::Poem)
            .unwrap();
        let cover = build_doc(&plan, idx, 0, 0);
        assert_eq!(cover.role, "cover");
        assert_eq!(cover.title.as_deref(), Some("一件礼物"));
        assert!(!cover.is_video);
        assert_eq!(cover.pageno, "1/9");
        assert_eq!(cover.page_count, 9);
        assert!(cover.fsr > 0.0);
        assert!((cover.dim - cover.style.dim_or() / 100.0).abs() < 1e-6);

        let body = build_doc(&plan, idx, 1, 0);
        assert_eq!(body.role, "lyric");
        assert_eq!(body.lines[0], "有一件礼物 你收到没有？");
        assert_eq!(body.pageno, "2/9");
    }

    #[test]
    fn video_item_doc_has_no_dim_and_src() {
        let plan = fixture_plan();
        let idx = plan
            .items
            .iter()
            .position(|i| i.kind() == ItemKind::Video)
            .unwrap();
        let doc = build_doc(&plan, idx, 0, 0);
        assert!(doc.is_video);
        assert_eq!(doc.dim, 0.0);
        assert!(doc.video_src.is_some());
        assert!(doc.audio_src.is_none());
    }

    #[test]
    fn countdown_doc_reads_secs_and_empty_plan_is_safe() {
        let mut plan = Plan::default();
        let mut it = hc_model::PlanItem::new(ItemKind::Countdown, "倒计时");
        it.set("secs", 600);
        it.set("lines", serde_json::json!([]));
        plan.items.push(it);
        let doc = build_doc(&plan, 0, 0, 0);
        assert_eq!(doc.countdown_secs, Some(600));
        assert_eq!(doc.item_type, "countdown");
        let empty = build_doc(&Plan::default(), 5, 5, 0);
        assert_eq!(empty.item_index, 5);
        assert!(empty.lines.is_empty());
        // 2026-12-28：新建空场次默认为全白底深字，不再黑底。
        assert_eq!(empty.bg_color, "#ffffff");
        assert_eq!(empty.style.color_or(), "#111111");
        assert_eq!(empty.style.bg_color_or(), "#ffffff");
    }

    #[test]
    fn countdown_with_cd_start_ticks_from_original_secs() {
        let mut plan = Plan::default();
        let mut it = hc_model::PlanItem::new(ItemKind::Countdown, "倒计时");
        it.set("secs", 600);
        it.set("lines", serde_json::json!([]));
        it.set("cdStart", 1_000_000i64);
        plan.items.push(it);
        // 刚点重新计时：满 600 秒
        assert_eq!(build_doc(&plan, 0, 0, 1_000_000).countdown_secs, Some(600));
        // 过了 65.4 秒：剩 535 秒
        assert_eq!(build_doc(&plan, 0, 0, 1_065_400).countdown_secs, Some(535));
        // 超时后钳到 0，不出现负数
        assert_eq!(build_doc(&plan, 0, 0, 9_000_000).countdown_secs, Some(0));
    }
}
