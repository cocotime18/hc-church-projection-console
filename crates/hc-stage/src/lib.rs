//! Direct2D + DirectWrite 舞台排版与绘制（预览/缩略图/投影共用）
//! 规格：docs/05-舞台渲染规格.md、docs/03 §1.6。
//! 已完成：P3-1 字体层、P3-2 文档模型、P3-3 文字排版、P3-4 绘制层、P3-5 组件、P3-6 离屏输出与共享
//! （render_bitmap / render_hwnd / 320×180 缩略图 / doc hash 位图缓存 / set_video_frame 视频帧注入）。
#![allow(unsafe_code)] // SAFETY: 系统封装层，每处 unsafe 均写 // SAFETY: 注释（docs/03 §6）

pub mod doc;
pub mod draw;
pub mod font;
pub mod text;

pub use doc::{build_doc, RenderDoc};
pub use draw::{BgraBitmap, DrawOpts};
pub use font::FontRegistry;

use hc_base::err::Result;
use hc_base::paths::Paths;
use hc_model::Plan;
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

/// 预览纹理尺寸（docs/05 §10）。
pub const PREVIEW_W: u32 = 960;
pub const PREVIEW_H: u32 = 540;
/// 页面墙缩略图尺寸（docs/05 §10）。
pub const THUMB_W: u32 = 320;
pub const THUMB_H: u32 = 180;

/// 视频帧槽位（docs/03 §1.6）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoSlot {
    Bg,
    Item,
}

/// 位图缓存键：(doc hash, w, h)。
type CacheKey = (u64, u32, u32);
type Cache = Vec<(CacheKey, BgraBitmap)>;

/// 舞台渲染器（docs/03 §1.6）：字体 + 排版 + 离屏绘制入口。只在 UI 线程使用（非 Send）。
pub struct StageRenderer {
    fonts: FontRegistry,
    assets_root: Option<PathBuf>,
    video_bg: Option<BgraBitmap>,
    video_item: Option<BgraBitmap>,
    /// 位图缓存：按 (doc hash, w, h) 命中直接返回（缩略图/预览重绘不重复排版）。
    cache: RefCell<Cache>,
}

impl StageRenderer {
    pub fn new() -> Result<StageRenderer> {
        Ok(StageRenderer {
            fonts: FontRegistry::new()?,
            // 图片块/叠加图片相对 assets/ 解析（hc.paths.json → assetsRoot）
            assets_root: Paths::discover().ok().map(|p| p.assets_root),
            video_bg: None,
            video_item: None,
            cache: RefCell::new(Vec::new()),
        })
    }

    pub fn fonts(&self) -> &FontRegistry {
        &self.fonts
    }

    pub fn build_doc(
        &self,
        plan: &Plan,
        item_idx: usize,
        page_idx: usize,
        now_ms: i64,
    ) -> RenderDoc {
        build_doc(plan, item_idx, page_idx, now_ms)
    }

    pub fn measure(&self, doc: &RenderDoc, stage_w: f32) -> Result<text::TextLayoutInfo> {
        Ok(text::measure_body(&self.fonts, doc, stage_w)?.1)
    }

    pub fn auto_fit_fs(&self, doc: &RenderDoc, stage_w: f32, stage_h: f32) -> Result<f32> {
        text::auto_fit_fs(&self.fonts, doc, stage_w, stage_h)
    }

    pub fn hit_test(
        &self,
        doc: &RenderDoc,
        x: f32,
        y: f32,
        stage_w: f32,
        stage_h: f32,
    ) -> Result<Option<text::TextHit>> {
        text::hit_test_text(&self.fonts, doc, stage_w, stage_h, x, y)
    }

    /// P7-8 逐字编辑：页内第 `idx` 个块若是文字块，返回其 layout 与块在舞台上的左上角（px）。
    fn block_text_layout(
        &self,
        doc: &RenderDoc,
        idx: usize,
        sw: f32,
        sh: f32,
    ) -> Option<(
        windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,
        f32,
        f32,
    )> {
        let b = doc.blocks.get(idx)?;
        if !matches!(b.kind(), "" | "text") {
            return None;
        }
        let bw = (b.w() / 100.0 * sw).max(1.0);
        let layout = text::block_layout(&self.fonts, doc, b, b.text(), sw, bw).ok()?;
        let (bx, by) = text::block_origin(b, b.text(), &layout, sw, sh);
        Some((layout, bx, by))
    }

    /// 命中页内第 `idx` 个文字块：`(x, y)` 是舞台像素坐标（如 1920×1080 舞台上的像素）。
    pub fn block_hit(
        &self,
        doc: &RenderDoc,
        idx: usize,
        x: f32,
        y: f32,
        sw: f32,
        sh: f32,
    ) -> Option<text::BlockHit> {
        let (layout, bx, by) = self.block_text_layout(doc, idx, sw, sh)?;
        text::hit_test_layout(&layout, x - bx, y - by)
    }

    /// 文字块光标矩形（舞台像素）：`[x, y, w, h]`；`pos16` = utf16 下标。
    pub fn block_caret(
        &self,
        doc: &RenderDoc,
        idx: usize,
        pos16: u32,
        sw: f32,
        sh: f32,
    ) -> Option<[f32; 4]> {
        let (layout, bx, by) = self.block_text_layout(doc, idx, sw, sh)?;
        let (x, y, w, h) = text::caret_rect(&layout, pos16)?;
        Some([bx + x, by + y, w, h])
    }

    /// 文字块字符区间（utf16）的排版矩形（舞台像素，每行一个 `[x, y, w, h]`）。
    pub fn block_range_rects(
        &self,
        doc: &RenderDoc,
        idx: usize,
        start16: u32,
        len16: u32,
        sw: f32,
        sh: f32,
    ) -> Vec<[f32; 4]> {
        let Some((layout, bx, by)) = self.block_text_layout(doc, idx, sw, sh) else {
            return Vec::new();
        };
        text::range_rects(&layout, start16, len16)
            .into_iter()
            .map(|(x, y, w, h)| [bx + x, by + y, w, h])
            .collect()
    }

    fn frames(&self) -> draw::VideoFrames<'_> {
        draw::VideoFrames {
            bg: self.video_bg.as_ref(),
            item: self.video_item.as_ref(),
        }
    }

    /// 注入视频帧（hc-media 解码后每帧调用；按值转移所有权，避免每帧克隆 8MB；会清缓存，下一帧重绘）。
    pub fn set_video_frame(&mut self, slot: VideoSlot, frame: BgraBitmap) {
        match slot {
            VideoSlot::Bg => self.video_bg = Some(frame),
            VideoSlot::Item => self.video_item = Some(frame),
        }
        self.cache.borrow_mut().clear();
    }

    /// 清掉某个槽位的视频帧（离开视频页/停止播放时）。
    pub fn clear_video_frame(&mut self, slot: VideoSlot) {
        match slot {
            VideoSlot::Bg => self.video_bg = None,
            VideoSlot::Item => self.video_item = None,
        }
        self.cache.borrow_mut().clear();
    }

    /// 2026-12-25（D4）：取出某槽位当前的视频帧 —— display 换帧时把旧帧的像素缓冲还给解码器帧池，
    /// 下一帧解码原地复用（不再每帧 8MB 新分配）。
    pub fn take_video_frame(&mut self, slot: VideoSlot) -> Option<BgraBitmap> {
        let old = match slot {
            VideoSlot::Bg => self.video_bg.take(),
            VideoSlot::Item => self.video_item.take(),
        };
        if old.is_some() {
            self.cache.borrow_mut().clear();
        }
        old
    }

    /// 渲染一页 → BGRA 位图（不走缓存；首次/强制重绘用）。
    pub fn render_bitmap(&self, doc: &RenderDoc, w: u32, h: u32) -> Result<BgraBitmap> {
        draw::render_bitmap(
            &self.fonts,
            doc,
            w,
            h,
            self.assets_root.as_deref(),
            self.frames(),
        )
    }

    /// 投影窗直画（D3D 无关的 Direct2D 窗口目标）。
    pub fn render_hwnd(&self, hwnd: isize, doc: &RenderDoc, w: u32, h: u32) -> Result<()> {
        draw::render_hwnd(
            &self.fonts,
            hwnd,
            doc,
            w,
            h,
            self.assets_root.as_deref(),
            self.frames(),
        )
    }

    /// `RenderDoc` 内容指纹（serde JSON 字节 → 64 位哈希），缓存键用。
    pub fn doc_hash(doc: &RenderDoc) -> u64 {
        let bytes = serde_json::to_vec(doc).unwrap_or_default();
        let mut h = DefaultHasher::new();
        bytes.hash(&mut h);
        h.finish()
    }

    /// 2026-12-25（V1 2 报告 §7）：这页的绘制是否依赖当前时间 —— `clock` / `timer` 块、通知跑马灯。
    /// 这些页面本来每秒就要重画；其余绝大多数页面与 now_ms 无关，缓存键不该每秒失效。
    pub fn doc_is_time_dependent(doc: &RenderDoc) -> bool {
        if doc.notice.is_some() {
            return true;
        }
        doc.blocks
            .iter()
            .any(|b| matches!(b.kind(), "clock" | "timer"))
    }

    /// 预览 / 叠加层 / 底图缓存键专用指纹：不含时间组件的页面把 `now_ms` 归零后再哈希，
    /// 同一内容跨秒仍命中 LRU。
    /// （旧：Preview/Overlay/Bg 传秒级 now_ms → doc_hash 每秒都变 → 8 条 LRU 每秒整体失效，
    ///   切页回来永远 miss → 重解 960×540 PNG。Thumb 早已固定 now_ms=0，这里推广到全部预览类。）
    /// 含 clock/timer/通知的页面仍用原 hash（含 now_ms）→ 每秒照常重画。
    pub fn doc_hash_stable(doc: &RenderDoc) -> u64 {
        if Self::doc_is_time_dependent(doc) {
            return Self::doc_hash(doc);
        }
        let mut c = doc.clone();
        c.now_ms = 0;
        Self::doc_hash(&c)
    }

    /// 按 (doc hash, w, h) 缓存的离屏渲染：内容没变不重排版/重绘。
    pub fn render_bitmap_cached(&self, doc: &RenderDoc, w: u32, h: u32) -> Result<BgraBitmap> {
        let key = (Self::doc_hash(doc), w, h);
        if let Some(hit) = self.cache.borrow().iter().find(|(k, _)| *k == key) {
            return Ok(hit.1.clone());
        }
        let bmp = self.render_bitmap(doc, w, h)?;
        let mut c = self.cache.borrow_mut();
        c.retain(|(k, _)| *k != key);
        c.push((key, bmp.clone()));
        if c.len() > 8 {
            c.remove(0);
        }
        Ok(bmp)
    }

    /// 页面墙缩略图 320×180（带缓存）。
    pub fn thumbnail(&self, doc: &RenderDoc) -> Result<BgraBitmap> {
        self.render_bitmap_cached(doc, THUMB_W, THUMB_H)
    }

    /// 页面墙缩略图（**不注入视频帧**）：视频背景画该页静态海报，避免缩略图跟着预览当前帧跑。
    /// 仍走整页离屏渲染缓存，避免新歌连续切页时每页都重新排版/绘制。
    pub fn thumbnail_static(&self, doc: &RenderDoc) -> Result<BgraBitmap> {
        self.render_bitmap_cached(doc, THUMB_W, THUMB_H)
    }

    /// 控制台预览 960×540（带缓存）。
    pub fn preview(&self, doc: &RenderDoc) -> Result<BgraBitmap> {
        self.render_bitmap_cached(doc, PREVIEW_W, PREVIEW_H)
    }

    /// v1.1 W3：透明叠加层（视频页用）——跳过背景层（视频帧/海报/视频节目本体），
    /// 只画压暗遮罩/叠加图片/块/正文/标题/倒计时/通知；输出 BGRA 预乘、透明底（α=0）。
    /// 前端 `<img>` 与 `<video>` 叠放：`<video>` 播视频、本图叠在上面。
    pub fn render_overlay_bitmap(&self, doc: &RenderDoc, w: u32, h: u32) -> Result<BgraBitmap> {
        draw::render_bitmap_with_opts(
            &self.fonts,
            doc,
            w,
            h,
            self.assets_root.as_deref(),
            draw::VideoFrames {
                bg: None,
                item: None,
            },
            DrawOpts {
                skip_bg: true,
                alpha_canvas: true,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_doc(r: &StageRenderer, lines: &str) -> RenderDoc {
        let mut doc = r.build_doc(&Plan::default(), 0, 0, 0);
        doc.lines = vec![lines.to_string()];
        doc
    }

    #[test]
    fn thumbnail_is_320x180_and_cache_is_stable() {
        let r = StageRenderer::new().unwrap();
        let doc = test_doc(&r, "缩略图缓存测试");
        let t1 = r.thumbnail(&doc).unwrap();
        assert_eq!(
            (t1.w, t1.h, t1.data.len()),
            (THUMB_W, THUMB_H, 320 * 180 * 4)
        );
        // 同一 doc 两次结果一致（第二次走缓存）
        assert_eq!(t1, r.thumbnail(&doc).unwrap());
        // 缓存里只留一条该键
        assert_eq!(r.cache.borrow().len(), 1);
        // doc 内容变 → hash 变 → 重算，画面不同
        let doc2 = test_doc(&r, "改了一行字");
        assert_ne!(
            StageRenderer::doc_hash(&doc),
            StageRenderer::doc_hash(&doc2)
        );
        let t2 = r.thumbnail(&doc2).unwrap();
        assert_ne!(t1, t2);
        assert_eq!(r.cache.borrow().len(), 2);
    }

    #[test]
    fn preview_is_960x540() {
        let r = StageRenderer::new().unwrap();
        let doc = test_doc(&r, "预览");
        let p = r.preview(&doc).unwrap();
        assert_eq!((p.w, p.h), (PREVIEW_W, PREVIEW_H));
    }

    #[test]
    fn overlay_bitmap_has_transparent_canvas_and_text_pixels() {
        let r = StageRenderer::new().unwrap();
        let mut doc = test_doc(&r, "叠加层文字 Overlay");
        doc.bg = "clip.mp4".into();
        doc.dim = 0.0;
        let bmp = r.render_overlay_bitmap(&doc, PREVIEW_W, PREVIEW_H).unwrap();
        assert_eq!(
            (bmp.w, bmp.h, bmp.data.len()),
            (PREVIEW_W, PREVIEW_H, (PREVIEW_W * PREVIEW_H * 4) as usize)
        );
        let alpha = |x: u32, y: u32| bmp.data[((y * bmp.w + x) * 4 + 3) as usize];
        for (x, y) in [
            (0, 0),
            (PREVIEW_W - 1, 0),
            (0, PREVIEW_H - 1),
            (PREVIEW_W - 1, PREVIEW_H - 1),
        ] {
            assert_eq!(alpha(x, y), 0, "四角应透明 ({x},{y})");
        }
        let lit = bmp.data.chunks_exact(4).filter(|p| p[3] > 32).count();
        assert!(lit > 200, "文字区应有非透明像素（got {lit}）");
        let opaque = bmp.data.chunks_exact(4).filter(|p| p[3] == 255).count();
        assert!(
            opaque * 2 < (bmp.w * bmp.h) as usize,
            "叠加层不应是整幅不透明底（opaque={opaque}）"
        );
    }

    #[test]
    fn overlay_bitmap_keeps_dim_as_semi_transparent_layer() {
        let r = StageRenderer::new().unwrap();
        let mut doc = test_doc(&r, "");
        doc.bg = "clip.mp4".into();
        doc.dim = 0.4;
        let bmp = r.render_overlay_bitmap(&doc, PREVIEW_W, PREVIEW_H).unwrap();
        let i = ((5 * bmp.w + 5) * 4) as usize;
        let a = bmp.data[i + 3];
        assert!(
            (90..=115).contains(&a),
            "dim=0.4 应给出约 102 的半透明压暗（got {a}）"
        );
        assert!(
            bmp.data[i] <= 2 && bmp.data[i + 1] <= 2 && bmp.data[i + 2] <= 2,
            "压暗层应是黑色"
        );
    }

    #[test]
    fn set_video_frame_changes_output_and_clears_cache() {
        let mut r = StageRenderer::new().unwrap();
        let doc = test_doc(&r, "视频页");
        let before = r.thumbnail(&doc).unwrap();
        assert_eq!(r.cache.borrow().len(), 1);
        let red = BgraBitmap {
            w: 2,
            h: 2,
            data: [0, 0, 255, 255].repeat(4),
        };
        r.set_video_frame(VideoSlot::Bg, red);
        assert!(r.cache.borrow().is_empty(), "注入视频帧应清空缓存");
        let after = r.thumbnail(&doc).unwrap();
        assert_ne!(before, after, "注入背景帧后画面应不同");
        r.clear_video_frame(VideoSlot::Bg);
        let cleared = r.thumbnail(&doc).unwrap();
        assert_eq!(before, cleared);
    }

    fn bright_bbox_norm(bmp: &BgraBitmap) -> (f32, f32, f32, f32) {
        let (mut minx, mut miny, mut maxx, mut maxy) = (u32::MAX, u32::MAX, 0u32, 0u32);
        for (i, p) in bmp.data.chunks_exact(4).enumerate() {
            if p[0] > 128 && p[1] > 128 && p[2] > 128 {
                let x = i as u32 % bmp.w;
                let y = i as u32 / bmp.w;
                minx = minx.min(x);
                maxx = maxx.max(x);
                miny = miny.min(y);
                maxy = maxy.max(y);
            }
        }
        (
            minx as f32 / bmp.w as f32,
            miny as f32 / bmp.h as f32,
            maxx as f32 / bmp.w as f32,
            maxy as f32 / bmp.h as f32,
        )
    }

    #[test]
    fn layout_scales_consistently_across_output_sizes() {
        let r = StageRenderer::new().unwrap();
        let doc = test_doc(&r, "比例一致");
        let a = bright_bbox_norm(&r.render_bitmap(&doc, 960, 540).unwrap());
        let b = bright_bbox_norm(&r.render_bitmap(&doc, 320, 180).unwrap());
        let c = bright_bbox_norm(&r.render_bitmap(&doc, 1920, 1080).unwrap());
        for (name, v) in [("960x540", a), ("320x180", b)] {
            let diffs = [v.0 - c.0, v.1 - c.1, v.2 - c.2, v.3 - c.3];
            for d in diffs {
                assert!(
                    d.abs() < 0.01,
                    "{name} 与 1080p 比例不一致: {:?} vs {:?}",
                    v,
                    c
                );
            }
        }
    }

    /// 2026-12-25（V1 2 报告 §7）：doc_hash_stable —— 静态页忽略 now_ms（跨秒命中 LRU）；
    /// 含 clock / timer / 通知跑马灯的页面仍按秒变（本来每秒就要重画）。
    #[test]
    fn doc_hash_stable_ignores_now_ms_unless_time_dependent() {
        let d = RenderDoc {
            now_ms: 1_000,
            ..Default::default()
        };
        let d2 = RenderDoc {
            now_ms: 5_000,
            ..d.clone()
        };
        // 原 hash 含 now_ms → 跨秒不同（证明问题真实存在）
        assert_ne!(StageRenderer::doc_hash(&d), StageRenderer::doc_hash(&d2));
        // 稳定 hash：静态页跨秒相同
        assert!(!StageRenderer::doc_is_time_dependent(&d));
        assert_eq!(
            StageRenderer::doc_hash_stable(&d),
            StageRenderer::doc_hash_stable(&d2),
            "无时间组件的静态页面应跨秒稳定，不每秒冲掉预览 LRU"
        );
        // 内容变了仍要变
        let mut d3 = d.clone();
        d3.lines = vec!["改字".into()];
        assert_ne!(
            StageRenderer::doc_hash_stable(&d),
            StageRenderer::doc_hash_stable(&d3)
        );

        // clock 块 → 时间相关
        let mut clock = d.clone();
        clock.blocks = vec![hc_model::Block::from_value(
            serde_json::json!({"type":"clock","x":0,"y":0,"w":50}),
        )
        .unwrap()];
        let clock2 = RenderDoc {
            now_ms: 5_000,
            ..clock.clone()
        };
        assert!(StageRenderer::doc_is_time_dependent(&clock));
        assert_ne!(
            StageRenderer::doc_hash_stable(&clock),
            StageRenderer::doc_hash_stable(&clock2),
            "clock 块跨秒必须变（时钟要跟着走）"
        );

        // timer 块 → 时间相关
        let mut timer = d.clone();
        timer.blocks = vec![hc_model::Block::from_value(
            serde_json::json!({"type":"timer","x":0,"y":0,"w":50,"timerSecs":600}),
        )
        .unwrap()];
        assert!(StageRenderer::doc_is_time_dependent(&timer));

        // 通知跑马灯 → 时间相关
        let mut notice = d.clone();
        notice.notice = Some(hc_model::NoticeState::new("通知", 1_000));
        let notice2 = RenderDoc {
            now_ms: 5_000,
            ..notice.clone()
        };
        assert!(StageRenderer::doc_is_time_dependent(&notice));
        assert_ne!(
            StageRenderer::doc_hash_stable(&notice),
            StageRenderer::doc_hash_stable(&notice2)
        );
    }
}
