//! 文字排版（docs/05 §4、§8；P3-3）。
//!
//! - 用 `IDWriteTextLayout` 排版：按 `.ln` 规则 `max-width = 层宽 86% × 94%`、可换行、行高倍数、对齐；
//! - 逐字 run：`SetFontSize / SetFontWeight / SetFontFamilyName` 按 utf16 区间覆盖；
//! - `auto_fit_fs`：二分找刚好不溢出安全区（底部留 12%）的最大字号（cqw，误差 ≤0.05）；
//! - `hit_test_text`：命中点 → 字节下标 / 行号（给逐字编辑用）。

use crate::doc::RenderDoc;
use crate::font::FontRegistry;
use hc_base::err::{HcError, Result};
use hc_model::{Block, Style, TextRun};
use windows::core::PCWSTR;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextLayout, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_HIT_TEST_METRICS, DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_JUSTIFIED, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_WORD_WRAPPING_WRAP,
};

/// 层左右内边距 7%（docs/05 §1）与 `.ln` max-width 94% 的合成宽度系数。
pub const TEXT_AREA_W: f32 = 0.86 * 0.94;
/// 层底部留白 12%（非 free 布局）。
pub const LAYER_PAD_BOTTOM: f32 = 0.12;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextLayoutInfo {
    pub width: f32,
    pub height: f32,
    pub line_count: u32,
    pub font_px: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextHit {
    pub byte: usize,
    pub line: u32,
    pub trailing: bool,
    pub inside: bool,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn align_flag(align: &str) -> windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT {
    match align {
        "left" => DWRITE_TEXT_ALIGNMENT_LEADING,
        "right" => DWRITE_TEXT_ALIGNMENT_TRAILING,
        "justify" => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
        _ => DWRITE_TEXT_ALIGNMENT_CENTER,
    }
}

/// 用已解析的字族与字号建 `IDWriteTextLayout`（含逐字 run 覆盖）。
#[allow(clippy::too_many_arguments)]
pub fn build_layout(
    fonts: &FontRegistry,
    text: &str,
    family: &str,
    fs_cqw: f32,
    stage_w: f32,
    bold: bool,
    line_height: f32,
    align: &str,
    max_width_px: f32,
    runs: &[TextRun],
) -> Result<IDWriteTextLayout> {
    let fam = fonts.resolve_family(family);
    let fam_w = wide(&fam);
    let font_px = fs_cqw * stage_w / 100.0;
    let weight = DWRITE_FONT_WEIGHT(if bold { 700 } else { 400 });
    let format = {
        // SAFETY: 字符串缓冲区 `fam_w` 在调用期间存活；`w!("zh-cn")` 为静态宽字符串。
        unsafe {
            fonts
                .factory()
                .CreateTextFormat(
                    PCWSTR(fam_w.as_ptr()),
                    &fonts.system_collection(),
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    font_px,
                    windows::core::w!("zh-cn"),
                )
                .map_err(|e| HcError::Invalid(format!("CreateTextFormat: {e}")))?
        }
    };
    let lh = if line_height > 0.1 { line_height } else { 1.16 };
    // SAFETY: format 由本函数创建，参数为合法枚举值。
    unsafe {
        format
            .SetTextAlignment(align_flag(align))
            .and_then(|_| format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR))
            .and_then(|_| format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP))
            .and_then(|_| {
                let spacing = font_px * lh;
                format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, spacing, spacing * 0.8)
            })
            .map_err(|e| HcError::Invalid(format!("SetTextFormat: {e}")))?;
    }
    let wide_text: Vec<u16> = text.encode_utf16().collect();
    let layout = {
        // SAFETY: `wide_text` 与 `format` 在调用期间有效。
        unsafe {
            fonts
                .factory()
                .CreateTextLayout(&wide_text, &format, max_width_px.max(1.0), 100_000.0)
                .map_err(|e| HcError::Invalid(format!("CreateTextLayout: {e}")))?
        }
    };
    if !runs.is_empty() {
        let mut start: u32 = 0;
        for run in runs {
            let len = run.text.encode_utf16().count() as u32;
            if len == 0 {
                continue;
            }
            let range = DWRITE_TEXT_RANGE {
                startPosition: start,
                length: len,
            };
            // SAFETY: range 落在 layout 文本长度内（由 runs 拼接保证）；宽字符串调用期间存活。
            unsafe {
                if let Some(fs) = run.fs {
                    let _ = layout.SetFontSize(fs * stage_w / 100.0, range);
                }
                if let Some(b) = run.bold {
                    let _ =
                        layout.SetFontWeight(DWRITE_FONT_WEIGHT(if b { 700 } else { 400 }), range);
                }
                if let Some(font) = &run.font {
                    let fam = fonts.resolve_family(font);
                    let fw = wide(&fam);
                    let _ = layout.SetFontFamilyName(PCWSTR(fw.as_ptr()), range);
                }
            }
            start += len;
        }
    }
    Ok(layout)
}

pub fn layout_info(layout: &IDWriteTextLayout, font_px: f32) -> Result<TextLayoutInfo> {
    let mut m = DWRITE_TEXT_METRICS::default();
    // SAFETY: m 为本地输出结构，指针有效。
    unsafe {
        layout
            .GetMetrics(&mut m)
            .map_err(|e| HcError::Invalid(format!("GetMetrics: {e}")))?;
    }
    Ok(TextLayoutInfo {
        width: m.width,
        height: m.height,
        line_count: m.lineCount,
        font_px,
    })
}

fn body_text(doc: &RenderDoc) -> String {
    doc.lines.join("\n")
}

/// 量当前页正文（按正文 `style`），用于命中/自动适配。
pub fn measure_body(
    fonts: &FontRegistry,
    doc: &RenderDoc,
    stage_w: f32,
) -> Result<(IDWriteTextLayout, TextLayoutInfo)> {
    let style = &doc.style;
    let text = body_text(doc);
    let fs_cqw = style.fs_or();
    let max_w = stage_w * TEXT_AREA_W;
    let layout = build_layout(
        fonts,
        &text,
        style.font_or(),
        fs_cqw,
        stage_w,
        style.bold_or(),
        style.line_height_or(),
        style.align_or(),
        max_w,
        &[],
    )?;
    let info = layout_info(&layout, fs_cqw * stage_w / 100.0)?;
    Ok((layout, info))
}

/// 一键适配：在 `[0.5, 20] cqw` 二分找「刚好铺满不溢出」的最大字号（安全高 = 舞台高 × 0.86）。
pub fn auto_fit_fs(
    fonts: &FontRegistry,
    doc: &RenderDoc,
    stage_w: f32,
    stage_h: f32,
) -> Result<f32> {
    let text = body_text(doc);
    if text.trim().is_empty() {
        return Ok(doc.style.fs_or());
    }
    let style = &doc.style;
    let max_w = stage_w * TEXT_AREA_W;
    let avail_h = stage_h * (1.0 - LAYER_PAD_BOTTOM);
    let mut lo: f32 = 0.5;
    let mut hi: f32 = 20.0;
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        let layout = build_layout(
            fonts,
            &text,
            style.font_or(),
            mid,
            stage_w,
            style.bold_or(),
            style.line_height_or(),
            style.align_or(),
            max_w,
            &[],
        )?;
        let info = layout_info(&layout, mid * stage_w / 100.0)?;
        if info.height <= avail_h {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(lo)
}

/// utf16 下标 → UTF-8 字节下标（逐字编辑用）。
pub fn utf16_to_byte(text: &str, pos: u32) -> usize {
    let mut u16_acc: u32 = 0;
    for (byte_idx, ch) in text.char_indices() {
        if u16_acc >= pos {
            return byte_idx;
        }
        u16_acc += ch.len_utf16() as u32;
    }
    text.len()
}

/// 命中测试（正文区；坐标相对舞台像素，16:9 非 free 布局：底部对齐、水平居中）。
pub fn hit_test_text(
    fonts: &FontRegistry,
    doc: &RenderDoc,
    stage_w: f32,
    stage_h: f32,
    x: f32,
    y: f32,
) -> Result<Option<TextHit>> {
    let text = body_text(doc);
    if text.is_empty() {
        return Ok(None);
    }
    let (layout, info) = measure_body(fonts, doc, stage_w)?;
    let max_w = stage_w * TEXT_AREA_W;
    let left = (stage_w - max_w) / 2.0;
    let top = stage_h * (1.0 - LAYER_PAD_BOTTOM) - info.height;
    let lx = x - left;
    let ly = y - top;
    if lx < 0.0 || ly < 0.0 || lx > max_w || ly > info.height {
        return Ok(None);
    }
    let mut trailing = BOOL(0);
    let mut inside = BOOL(0);
    let mut m = DWRITE_HIT_TEST_METRICS::default();
    // SAFETY: 均为本地输出变量，指针有效。
    let res = unsafe { layout.HitTestPoint(lx, ly, &mut trailing, &mut inside, &mut m) };
    if res.is_err() {
        return Ok(None);
    }
    let byte = utf16_to_byte(&text, m.textPosition);
    let line = text[..byte].bytes().filter(|b| *b == b'\n').count() as u32;
    Ok(Some(TextHit {
        byte,
        line,
        trailing: trailing.as_bool(),
        inside: inside.as_bool(),
    }))
}

/// 自由块（`text` 类）是否加粗（旧数据里 `bold` 可能是 bool/字符串/数字；缺省 true，与 draw 一致）。
fn block_bold(b: &Block) -> bool {
    match b.get("bold") {
        Some(serde_json::Value::Bool(x)) => *x,
        Some(serde_json::Value::String(s)) => !matches!(s.trim(), "false" | "0" | ""),
        Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        _ => true,
    }
}

/// 6.3 `pageBlockHTML` 的单行缩字规则：`h>0 && h/fs<=3 && 无换行` → 按宽度估算把字号缩到塞得下（cqw，保留 2 位）。
/// 返回 `Some(有效字号)` 表示这一块按「单行不换行」画（宽度可溢出块框）；`None` = 普通可换行块。
pub fn one_line_fs(b: &Block, text: &str) -> Option<f32> {
    let fs0 = if b.fs() > 0.0 { b.fs() } else { 4.0 };
    let h = b.h();
    if h <= 0.0 || (h / fs0) > 3.0 || text.contains('\n') {
        return None;
    }
    let units: f32 = text
        .chars()
        .map(|ch| match ch {
            '\u{3400}'..='\u{9fff}' => 1.0,
            ' ' => 0.3,
            _ => 0.55,
        })
        .sum::<f32>()
        .max(1.0);
    let fit = b.w() * 0.98 / units;
    let fs = if fit > 0.0 && fit < fs0 {
        (fit * 100.0).round() / 100.0
    } else {
        fs0
    };
    Some(fs)
}

/// 文字块是否按 6.3 单行规则布局（不换行）。
pub fn block_nowrap(b: &Block, text: &str) -> bool {
    one_line_fs(b, text).is_some()
}

/// 文字块 / 动态组件的 layout（P7-8：与 `draw_fb_text` 完全同一套参数；命中测试、光标、选区矩形复用）。
/// 6.3 单行缩字块：有效字号按规则缩小 + 不换行（超宽左对齐布局；水平位置由 `block_origin` 算）。
pub fn block_layout(
    fonts: &FontRegistry,
    doc: &RenderDoc,
    b: &Block,
    text: &str,
    sw: f32,
    bw: f32,
) -> Result<IDWriteTextLayout> {
    let align = if b.align().is_empty() {
        "center"
    } else {
        b.align()
    };
    let family = if b.font().is_empty() {
        doc.style.font_or()
    } else {
        b.font()
    };
    let lh = if b.lh() > 0.0 {
        b.lh()
    } else {
        doc.style.line_height_or()
    };
    let runs = b.runs();
    let one = one_line_fs(b, text);
    let fs = one.unwrap_or_else(|| if b.fs() > 0.0 { b.fs() } else { 4.0 });
    let (al, max_w) = if one.is_some() {
        ("left", sw.max(bw) * 10.0)
    } else {
        (align, bw.max(1.0))
    };
    build_layout(
        fonts,
        text,
        family,
        fs,
        sw,
        block_bold(b),
        lh,
        al,
        max_w,
        &runs,
    )
}

/// 6.3 文字块的绘制原点（舞台 px）：单行不换行块按 `align` 在块宽内对齐（可溢出块框）；
/// `valign:"middle"` 且有 `h` → 在块高内垂直居中。`layout` 必须由 `block_layout` 生成。
pub fn block_origin(
    b: &Block,
    text: &str,
    layout: &IDWriteTextLayout,
    sw: f32,
    sh: f32,
) -> (f32, f32) {
    let mut x = b.x() / 100.0 * sw;
    let mut y = b.y() / 100.0 * sh;
    let bw = b.w() / 100.0 * sw;
    if block_nowrap(b, text) {
        let len16 = text.encode_utf16().count() as u32;
        let rects = range_rects(layout, 0, len16);
        let (mut l, mut r) = (f32::MAX, f32::MIN);
        for (rl, _, rw, _) in &rects {
            l = l.min(*rl);
            r = r.max(*rl + *rw);
        }
        let tw = if r > l { r - l } else { 0.0 };
        x += match b.align() {
            "left" => 0.0,
            "right" => bw - tw,
            _ => (bw - tw) / 2.0,
        };
    }
    if b.valign() == "middle" && b.h() > 0.0 {
        if let Ok(info) = layout_info(layout, 0.0) {
            y += (b.h() / 100.0 * sh - info.height) / 2.0;
        }
    }
    (x, y)
}

/// 文字块命中结果（utf16 下标 + 是否在字形右半边）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockHit {
    pub utf16: usize,
    pub trailing: bool,
    pub inside: bool,
}

/// 在 layout 内的 (lx, ly) 命中（块坐标：原点=块左上角，单位=舞台像素）。
pub fn hit_test_layout(layout: &IDWriteTextLayout, lx: f32, ly: f32) -> Option<BlockHit> {
    let mut trailing = BOOL(0);
    let mut inside = BOOL(0);
    let mut m = DWRITE_HIT_TEST_METRICS::default();
    // SAFETY: 本地输出变量，指针有效。
    if unsafe { layout.HitTestPoint(lx, ly, &mut trailing, &mut inside, &mut m) }.is_err() {
        return None;
    }
    Some(BlockHit {
        utf16: m.textPosition as usize,
        trailing: trailing.as_bool(),
        inside: inside.as_bool(),
    })
}

fn range_metrics(
    layout: &IDWriteTextLayout,
    start: u32,
    len: u32,
) -> Option<Vec<DWRITE_HIT_TEST_METRICS>> {
    let mut count: u32 = 0;
    // 第一趟拿数量（缓冲区不够时返回 E_NOT_SUFFICIENT_BUFFER，但 count 已写好）。
    let _ = unsafe { layout.HitTestTextRange(start, len, 0.0, 0.0, None, &mut count) };
    if count == 0 {
        return Some(Vec::new());
    }
    let mut buf = vec![DWRITE_HIT_TEST_METRICS::default(); count as usize];
    let mut got: u32 = 0;
    // SAFETY: buf 长度 = count，本地有效。
    if unsafe { layout.HitTestTextRange(start, len, 0.0, 0.0, Some(&mut buf), &mut got) }.is_err() {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

/// 字符区间 `[start16, start16+len16)` 的排版矩形（块坐标，px）：`(left, top, width, height)` 每行一个。
pub fn range_rects(
    layout: &IDWriteTextLayout,
    start16: u32,
    len16: u32,
) -> Vec<(f32, f32, f32, f32)> {
    range_metrics(layout, start16, len16)
        .unwrap_or_default()
        .into_iter()
        .map(|m| (m.left, m.top, m.width, m.height))
        .collect()
}

/// 光标矩形（块坐标，px）：`(x, y, width, height)`；`pos16` = utf16 下标。
pub fn caret_rect(layout: &IDWriteTextLayout, pos16: u32) -> Option<(f32, f32, f32, f32)> {
    let m = range_metrics(layout, pos16, 0)?;
    let first = m.first()?;
    Some((first.left, first.top, first.width.max(1.0), first.height))
}

/// utf16 下标 → 字符（Unicode scalar）下标（逐字编辑的选区按字符存）。
pub fn utf16_to_char(text: &str, pos16: usize) -> usize {
    let mut u16pos = 0usize;
    for (ci, ch) in text.chars().enumerate() {
        let n = ch.len_utf16();
        if u16pos + n > pos16 {
            return ci;
        }
        u16pos += n;
    }
    text.chars().count()
}

/// 字符下标 → utf16 下标（反向换算）。
pub fn char_to_utf16(text: &str, char_idx: usize) -> u32 {
    text.chars()
        .take(char_idx)
        .map(|c| c.len_utf16() as u32)
        .sum()
}

/// 供后续绘制层复用：取当前页正文 `Style` 的常用量。
pub fn style_metrics(style: &Style, stage_w: f32) -> (f32, f32) {
    let font_px = style.fs_or() * stage_w / 100.0;
    (font_px, font_px * style.line_height_or())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hc_model::Style;

    fn doc_with(lines: &[&str], fs: f32) -> RenderDoc {
        let mut style = Style::default_body();
        style.fs = Some(serde_json::Number::from_f64(fs as f64).unwrap());
        RenderDoc {
            style,
            lines: lines.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn multiline_wraps_and_measures() {
        let fonts = FontRegistry::new().unwrap();
        let d = doc_with(&["一二三四五六七八九十".repeat(6).as_str()], 6.0);
        let (_, info) = measure_body(&fonts, &d, 1000.0).unwrap();
        assert!(info.line_count >= 2, "line_count={}", info.line_count);
        assert!(info.width <= 1000.0 * TEXT_AREA_W + 1.0);
        assert!(info.height > info.font_px);
        assert!((info.font_px - 60.0).abs() < 0.01);
    }

    #[test]
    fn per_char_runs_change_width() {
        let fonts = FontRegistry::new().unwrap();
        let text = "天地玄黄";
        let base = build_layout(
            &fonts,
            text,
            "Microsoft YaHei",
            6.0,
            1000.0,
            false,
            1.2,
            "left",
            2000.0,
            &[],
        )
        .unwrap();
        let bi = layout_info(&base, 60.0).unwrap();
        let runs = vec![
            TextRun {
                text: "天地".into(),
                ..Default::default()
            },
            TextRun {
                text: "玄黄".into(),
                fs: Some(12.0),
                ..Default::default()
            },
        ];
        let big = build_layout(
            &fonts,
            text,
            "Microsoft YaHei",
            6.0,
            1000.0,
            false,
            1.2,
            "left",
            2000.0,
            &runs,
        )
        .unwrap();
        let gi = layout_info(&big, 60.0).unwrap();
        assert!(
            gi.width > bi.width + 10.0,
            "base={} big={}",
            bi.width,
            gi.width
        );
    }

    #[test]
    fn auto_fit_shrinks_for_long_text_and_fits() {
        let fonts = FontRegistry::new().unwrap();
        let short = doc_with(&["短句"], 6.0);
        let long = doc_with(&["很长的一段歌词".repeat(12).as_str()], 6.0);
        let fs_short = auto_fit_fs(&fonts, &short, 1920.0, 1080.0).unwrap();
        let fs_long = auto_fit_fs(&fonts, &long, 1920.0, 1080.0).unwrap();
        assert!(fs_short > fs_long, "short={fs_short} long={fs_long}");
        assert!((0.5..=20.0).contains(&fs_short));
        // 适配结果不溢出
        let mut d = long.clone();
        d.style.fs = Some(serde_json::Number::from_f64(fs_long as f64).unwrap());
        let (_, info) = measure_body(&fonts, &d, 1920.0).unwrap();
        assert!(info.height <= 1080.0 * (1.0 - LAYER_PAD_BOTTOM) + 0.5);
    }

    #[test]
    fn hit_test_hits_text_and_misses_outside() {
        let fonts = FontRegistry::new().unwrap();
        let d = doc_with(&["你好世界"], 6.0);
        // 正文区贴底（底部留 12%）：取底部留白上方一点作为命中点
        let hit = hit_test_text(&fonts, &d, 1000.0, 562.5, 500.0, 562.5 * 0.86).unwrap();
        assert!(hit.is_some(), "中心偏下应命中");
        let h = hit.unwrap();
        assert!(h.byte <= "你好世界".len());
        assert!(hit_test_text(&fonts, &d, 1000.0, 562.5, 2.0, 2.0)
            .unwrap()
            .is_none());
    }

    #[test]
    fn utf16_to_byte_maps_ascii_and_cjk() {
        let s = "a中b";
        assert_eq!(utf16_to_byte(s, 0), 0);
        assert_eq!(utf16_to_byte(s, 1), 1);
        assert_eq!(utf16_to_byte(s, 2), 4);
        assert_eq!(utf16_to_byte(s, 3), 5);
    }

    #[test]
    fn one_line_shrink_follows_63_rule() {
        // 6.3 示例晚堂副标题：h=8.24 fs=3.85 w=76.2 → h/fs<=3 且无换行 → 按宽估缩字号
        let b = Block::from_value(serde_json::json!({
            "type":"text","w":76.2,"h":8.24,"fs":3.85,"lh":1.2,"align":"center",
            "text":"欢迎参加聚会，践行大使命，成为伟大的基督徒。"
        }))
        .unwrap();
        let fs = one_line_fs(&b, b.text()).expect("应判为单行缩字块");
        assert!(fs < 3.85 && fs > 3.5, "应缩小字号 fs={fs}");
        // 有换行 → 普通换行块
        let m = Block::from_value(
            serde_json::json!({"type":"text","w":80,"h":20,"fs":5,"text":"一\n二"}),
        )
        .unwrap();
        assert!(one_line_fs(&m, m.text()).is_none());
        // h/fs>3 → 普通块
        let t = Block::from_value(
            serde_json::json!({"type":"text","w":80,"h":30,"fs":5,"text":"一二三"}),
        )
        .unwrap();
        assert!(one_line_fs(&t, t.text()).is_none());
        // 没 h → 普通块
        let n = Block::from_value(serde_json::json!({"type":"text","w":80,"fs":5,"text":"一二三"}))
            .unwrap();
        assert!(one_line_fs(&n, n.text()).is_none());
        // 宽度足够：字号不变，但仍是单行不换行（h/fs=3 刚好卡在阈值上）
        let w = Block::from_value(
            serde_json::json!({"type":"text","w":100,"h":15,"fs":5,"text":"一二三"}),
        )
        .unwrap();
        assert_eq!(one_line_fs(&w, w.text()), Some(5.0));
        assert!(block_nowrap(&w, w.text()));
    }

    #[test]
    fn block_origin_centers_valign_middle_and_keeps_top_otherwise() {
        let fonts = FontRegistry::new().unwrap();
        let doc = RenderDoc::default();
        let (sw, sh) = (1920.0_f32, 1080.0_f32);
        let b = Block::from_value(serde_json::json!({
            "type":"text","x":28.21,"y":3.82,"w":50.62,"h":25.37,"fs":11.88,"lh":1.2,
            "align":"center","valign":"middle","text":"示例晚堂"
        }))
        .unwrap();
        let layout = block_layout(&fonts, &doc, &b, b.text(), sw, b.w() / 100.0 * sw).unwrap();
        let (x, y) = block_origin(&b, b.text(), &layout, sw, sh);
        let info = layout_info(&layout, 0.0).unwrap();
        let want_y = 3.82 / 100.0 * sh + (25.37 / 100.0 * sh - info.height) / 2.0;
        assert!((y - want_y).abs() < 0.01, "y={y} want={want_y}");
        // 单行不换行块水平居中：x = 块左 + (块宽 - 文本宽)/2
        let len16 = "示例晚堂".encode_utf16().count() as u32;
        let rects = range_rects(&layout, 0, len16);
        let tw = rects.first().map(|r| r.2).unwrap_or(0.0);
        let want_x = 28.21 / 100.0 * sw + (50.62 / 100.0 * sw - tw) / 2.0;
        assert!((x - want_x).abs() < 1.0, "x={x} want={want_x} tw={tw}");
        // 没有 valign → 贴块顶
        let b2 = Block::from_value(serde_json::json!({
            "type":"text","x":10,"y":20,"w":50,"h":25.37,"fs":11.88,"lh":1.2,"text":"示例晚堂"
        }))
        .unwrap();
        let l2 = block_layout(&fonts, &doc, &b2, b2.text(), sw, b2.w() / 100.0 * sw).unwrap();
        let (_x2, y2) = block_origin(&b2, b2.text(), &l2, sw, sh);
        assert!((y2 - 20.0 / 100.0 * sh).abs() < 0.01);
    }
}
