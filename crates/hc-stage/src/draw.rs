//! Direct2D 绘制层（docs/05 §3/§4/§5；P3-4）。
//!
//! 当前实现：离屏 WIC 位图目标 → 纯色背景、整页压暗遮罩、叠加图片（`.ovl`，`pageImages[i]`）、
//! 正文（两层硬阴影、底衬圆角框、字色）、封面标题、自由排版块（`blocks`：text / img / shape）。
//! 说明：旧 `.meta/.pageno` 在投影页是 `display:none`，不绘制；真高斯模糊阴影、
//! 动态组件（clock/timer/倒计时/通知）与 `render_hwnd` 见 P3-5/P3-6。

use crate::doc::RenderDoc;
use crate::font::FontRegistry;
use crate::text::{self, LAYER_PAD_BOTTOM, TEXT_AREA_W};
use hc_base::err::{HcError, Result};
use hc_model::{Block, Style};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{GENERIC_READ, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_RECT_U, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_DEFAULT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextLayout, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory,
    WICBitmapCacheOnLoad, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
    WICBitmapLockWrite, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnLoad, WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

/// BGRA 预乘位图（WIC 32bppPBGRA，与 egui 纹理/PNG 写入兼容）。
#[derive(Debug, Clone, PartialEq)]
pub struct BgraBitmap {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

/// 离屏渲染选项（v1.1 W3）：视频页透明叠加层用。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DrawOpts {
    /// 跳过背景层：背景视频帧/海报、底衬色、压暗遮罩、叠加图片（z-index 1）、视频节目本体都不画。
    pub skip_bg: bool,
    /// 透明画布：清屏成全透明（不画底衬色），文字改灰度抗锯齿（ClearType 在透明底上会出彩边）。
    pub alpha_canvas: bool,
}

/// 解析 `#rrggbb` / `#rgb` → 归一化 rgb（0..1）；解析失败给黑色。
pub fn parse_hex_color(s: &str) -> (f32, f32, f32) {
    let t = s.trim();
    if let Some(inner) = t.strip_prefix("rgb(").or_else(|| t.strip_prefix("rgba(")) {
        let inner = inner.trim_end_matches(')');
        let n: Vec<f32> = inner
            .split([',', ' '])
            .filter_map(|x| x.trim().parse::<f32>().ok())
            .collect();
        if n.len() >= 3 {
            return (n[0] / 255.0, n[1] / 255.0, n[2] / 255.0);
        }
    }
    let h = t.trim_start_matches('#');
    let parse = |x: &str| u8::from_str_radix(x, 16).ok();
    match h.len() {
        6 => {
            if let (Some(r), Some(g), Some(b)) = (parse(&h[0..2]), parse(&h[2..4]), parse(&h[4..6]))
            {
                return (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
            }
            (0.0, 0.0, 0.0)
        }
        3 => {
            let d = |c: u8| {
                let v = (c as char).to_digit(16).unwrap_or(0) as u8;
                (v * 17) as f32 / 255.0
            };
            let bytes = h.as_bytes();
            (d(bytes[0]), d(bytes[1]), d(bytes[2]))
        }
        _ => (0.0, 0.0, 0.0),
    }
}

fn color_f(rgb: (f32, f32, f32), alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgb.0,
        g: rgb.1,
        b: rgb.2,
        a: alpha.clamp(0.0, 1.0),
    }
}

fn solid(rt: &ID2D1RenderTarget, c: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush> {
    // SAFETY: 颜色结构本地有效。
    unsafe {
        rt.CreateSolidColorBrush(&c, None)
            .map_err(|e| HcError::Invalid(format!("CreateSolidColorBrush: {e}")))
    }
}

fn fill_rect(rt: &ID2D1RenderTarget, rect: D2D_RECT_F, c: D2D1_COLOR_F) -> Result<()> {
    let brush = solid(rt, c)?;
    // SAFETY: rect 本地有效；brush 由本函数创建并存活。
    unsafe { rt.FillRectangle(&rect, &brush) };
    Ok(())
}

/// 叠加图片路径解析：绝对路径直用；相对路径相对 `assets/`（旧 `mediaUrl` 口径）。
pub fn resolve_image(assets_root: Option<&Path>, src: &str) -> Option<PathBuf> {
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    let p = Path::new(src);
    if p.is_absolute() {
        return Some(p.to_path_buf());
    }
    let root = assets_root?;
    let rel = src
        .strip_prefix("assets/")
        .or_else(|| src.strip_prefix("assets\\"))
        .unwrap_or(src);
    Some(root.join(rel))
}

/// 真高斯模糊阴影（CPU 可分离卷积）：把文字 layout 画到临时 WIC 位图 → 对 alpha 做高斯核横向+纵向卷积 →
/// 按阴影色/强度预乘写回 → DrawBitmap 到主渲染目标（偏移 dx/dy，模糊半径 blur_px）。WIC/HWND 目标通用。
#[allow(clippy::too_many_arguments)]
fn draw_gauss_shadow(
    rt: &ID2D1RenderTarget,
    layout: &IDWriteTextLayout,
    x: f32,
    y: f32,
    strength: f32,
    blur_px: f32,
    dx: f32,
    dy: f32,
    rgb: (f32, f32, f32),
) -> Result<()> {
    if strength <= 0.0 {
        return Ok(());
    }
    let mut tm = DWRITE_TEXT_METRICS::default();
    // SAFETY: tm 本地有效。
    if unsafe { layout.GetMetrics(&mut tm) }.is_err() {
        return Ok(());
    }
    let sigma = (blur_px.max(0.35)) * 0.5;
    let radius = ((sigma * 3.0).ceil() as i32).clamp(1, 48);
    let pad = radius as f32 + 2.0;
    let tw = ((tm.width.max(8.0).ceil() as i32) + 2 * pad as i32 + 2).clamp(8, 8192) as u32;
    let th = ((tm.height.max(8.0).ceil() as i32) + 2 * pad as i32 + 2).clamp(8, 8192) as u32;
    let (wic, d2d) = factories()?;
    // SAFETY: 临时 WIC 位图/渲染目标本地有效。
    let bitmap =
        unsafe { wic.CreateBitmap(tw, th, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad) }
            .map_err(|e| HcError::Invalid(format!("gauss shadow WIC bitmap: {e}")))?;
    let props = d2d_props(tw, th);
    // SAFETY: bitmap/props 本地有效。
    let wrt = unsafe { d2d.CreateWicBitmapRenderTarget(&bitmap, &props) }
        .map_err(|e| HcError::Invalid(format!("gauss shadow RT: {e}")))?;
    let white = D2D1_COLOR_F {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let wbr = solid(&wrt, white)?;
    // SAFETY: BeginDraw/EndDraw 配对；layout/brush 在调用期间有效。
    unsafe {
        wrt.BeginDraw();
        let zero = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        wrt.Clear(Some(&zero));
        wrt.DrawTextLayout(
            D2D_POINT_2F { x: pad, y: pad },
            layout,
            &wbr,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
    }
    let _ = unsafe { wrt.EndDraw(None, None) };
    let stride = tw * 4;
    let mut buf = vec![0u8; (stride * th) as usize];
    let rect = WICRect {
        X: 0,
        Y: 0,
        Width: tw as i32,
        Height: th as i32,
    };
    // SAFETY: buf 长度 = stride*th。
    unsafe { bitmap.CopyPixels(&rect, stride, &mut buf) }
        .map_err(|e| HcError::Invalid(format!("gauss shadow CopyPixels: {e}")))?;
    let n = (tw * th) as usize;
    let mut alpha = vec![0.0f32; n];
    for i in 0..n {
        alpha[i] = buf[i * 4 + 3] as f32;
    }
    // 高斯核（归一化）
    let mut kernel = vec![0.0f32; (radius * 2 + 1) as usize];
    let mut ksum = 0.0f32;
    for (i, kv) in kernel.iter_mut().enumerate() {
        let d = i as f32 - radius as f32;
        let v = (-(d * d) / (2.0 * sigma * sigma)).exp();
        *kv = v;
        ksum += v;
    }
    for kv in &mut kernel {
        *kv /= ksum;
    }
    let w = tw as usize;
    let h = th as usize;
    let mut tmp = vec![0.0f32; n];
    // 横向卷积
    for yy in 0..h {
        let row = yy * w;
        for xx in 0..w {
            let mut acc = 0.0f32;
            for (ki, kv) in kernel.iter().enumerate() {
                let sx = xx as isize + ki as isize - radius as isize;
                if sx >= 0 && (sx as usize) < w {
                    acc += alpha[row + sx as usize] * kv;
                }
            }
            tmp[row + xx] = acc;
        }
    }
    // 纵向卷积
    for yy in 0..h {
        for xx in 0..w {
            let mut acc = 0.0f32;
            for (ki, kv) in kernel.iter().enumerate() {
                let sy = yy as isize + ki as isize - radius as isize;
                if sy >= 0 && (sy as usize) < h {
                    acc += tmp[sy as usize * w + xx] * kv;
                }
            }
            alpha[yy * w + xx] = acc;
        }
    }
    for i in 0..n {
        let av = (alpha[i] * strength).clamp(0.0, 255.0) as u8;
        let af = av as f32 / 255.0;
        let pr = (rgb.0.clamp(0.0, 1.0) * af * 255.0).round() as u8;
        let pg = (rgb.1.clamp(0.0, 1.0) * af * 255.0).round() as u8;
        let pb = (rgb.2.clamp(0.0, 1.0) * af * 255.0).round() as u8;
        buf[i * 4] = pb;
        buf[i * 4 + 1] = pg;
        buf[i * 4 + 2] = pr;
        buf[i * 4 + 3] = av;
    }
    // 写回模糊后的像素（IWICBitmap 无 WritePixels，用 Lock + GetDataPointer）
    // SAFETY: buf 长度 = stride*th；锁范围覆盖整张位图。
    let lock = unsafe { bitmap.Lock(&rect, WICBitmapLockWrite.0 as u32) }
        .map_err(|e| HcError::Invalid(format!("gauss shadow Lock: {e}")))?;
    let mut sz = 0u32;
    let mut ptr: *mut u8 = std::ptr::null_mut();
    // SAFETY: 指针由 WIC 位图锁持有，锁解锁前有效。
    unsafe { lock.GetDataPointer(&mut sz, &mut ptr) }
        .map_err(|e| HcError::Invalid(format!("gauss shadow GetDataPointer: {e}")))?;
    if !ptr.is_null() && (sz as usize) >= buf.len() {
        // SAFETY: sz 覆盖整张位图缓冲。
        let dst = unsafe { std::slice::from_raw_parts_mut(ptr, buf.len()) };
        dst.copy_from_slice(&buf);
    }
    drop(lock);
    // SAFETY: bitmap 本地有效；用主渲染目标的 CreateBitmapFromWicBitmap 生成兼容位图。
    let dbmp: ID2D1Bitmap = unsafe { rt.CreateBitmapFromWicBitmap(&bitmap, None) }
        .map_err(|e| HcError::Invalid(format!("gauss shadow D2D bitmap: {e}")))?;
    let dest = D2D_RECT_F {
        left: x + dx - pad,
        top: y + dy - pad,
        right: x + dx - pad + tw as f32,
        bottom: y + dy - pad + th as f32,
    };
    let src = D2D_RECT_F {
        left: 0.0,
        top: 0.0,
        right: tw as f32,
        bottom: th as f32,
    };
    // SAFETY: dest/src 本地有效；基础 ID2D1RenderTarget::DrawBitmap 返回 ()。
    unsafe {
        rt.DrawBitmap(
            &dbmp,
            Some(&dest),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            Some(&src),
        );
    }
    Ok(())
}

/// 画一个已排好的文字布局：真高斯模糊阴影（CPU 可分离卷积）+ 正文。
#[allow(clippy::too_many_arguments)]
fn draw_layout(
    rt: &ID2D1RenderTarget,
    layout: &IDWriteTextLayout,
    x: f32,
    y: f32,
    k: f32,
    sh: f32,
    rgb: (f32, f32, f32),
    alpha: f32,
) -> Result<()> {
    if sh > 0.0 {
        let _ = draw_gauss_shadow(rt, layout, x, y, sh, 4.0 * k, 0.0, 3.0 * k, (0.0, 0.0, 0.0));
    }
    let brush = solid(rt, color_f(rgb, alpha))?;
    // SAFETY: layout/brush 本地有效。
    unsafe {
        rt.DrawTextLayout(
            D2D_POINT_2F { x, y },
            layout,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
    }
    Ok(())
}
/// 画一段文字（正文或标题）：可选底衬 + 阴影 + 正文。
/// `layout/info` 由调用方建好传入（draw_doc 量高度时已经 build_layout 过一次，别再建第二遍）。
#[allow(clippy::too_many_arguments)]
fn draw_text_block_with_layout(
    rt: &ID2D1RenderTarget,
    style: &Style,
    layout: &IDWriteTextLayout,
    info: text::TextLayoutInfo,
    stage_w: f32,
    origin: (f32, f32),
    max_w: f32,
    allow_bg: bool,
) -> Result<()> {
    let k = stage_w / 1920.0;
    let (ox, oy) = origin;

    // 底衬：bgAlpha > 0 时画圆角矩形（圆角 6px@1080p，按字号留 .02em/.1em 内边距）
    if allow_bg && style.bg_alpha_or() > 0.0 {
        let pad_x = info.font_px * 0.1;
        let pad_y = info.font_px * 0.02;
        let rect = D2D_RECT_F {
            left: ox - pad_x,
            top: oy - pad_y,
            right: ox + max_w + pad_x,
            bottom: oy + info.height + pad_y,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 6.0 * k,
            radiusY: 6.0 * k,
        };
        let brush = solid(
            rt,
            color_f(
                parse_hex_color(style.bg_color_or()),
                style.bg_alpha_or() / 100.0,
            ),
        )?;
        // SAFETY: rr/brush 本地有效。
        unsafe { rt.FillRoundedRectangle(&rr, &brush) };
    }

    draw_layout(
        rt,
        layout,
        ox,
        oy,
        k,
        style.shadow_or() / 100.0,
        parse_hex_color(style.color_or()),
        1.0,
    )
}

/// 读块数字字段（数字或数字字符串）。
fn f32_field(b: &Block, key: &str) -> Option<f32> {
    b.get(key).and_then(|v| match v {
        serde_json::Value::Number(n) => n.as_f64().map(|x| x as f32),
        serde_json::Value::String(s) => s.trim().parse::<f32>().ok(),
        _ => None,
    })
}

/// 读块布尔字段（旧数据里有 `"shadow":"false"` 这类字符串写法）。
fn bool_field(b: &Block, key: &str, default: bool) -> bool {
    match b.get(key) {
        Some(serde_json::Value::Bool(x)) => *x,
        Some(serde_json::Value::String(s)) => !matches!(s.trim(), "false" | "0" | ""),
        Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        _ => default,
    }
}

/// 6.3 CSS `text-shadow` 一层：颜色(0..1 rgb) / 不透明度 / 偏移与模糊（em）。
#[derive(Debug, Clone, PartialEq)]
struct CssShadow {
    rgb: (f32, f32, f32),
    alpha: f32,
    dx: f32,
    dy: f32,
    blur: f32,
}

/// 解析 `#hex` / `rgb(r,g,b)` / `rgba(r,g,b,a)` → (归一化 rgb, alpha)；失败 None。
fn parse_css_color(tok: &str) -> Option<((f32, f32, f32), f32)> {
    let t = tok.trim();
    if let Some(inner) = t.strip_prefix("rgba(").or_else(|| t.strip_prefix("rgb(")) {
        let inner = inner.trim_end_matches(')');
        let n: Vec<f32> = inner
            .split([',', ' ', '/'])
            .filter_map(|x| x.trim().parse::<f32>().ok())
            .collect();
        if n.len() >= 3 {
            let a = if n.len() >= 4 { n[3] } else { 1.0 };
            return Some((
                (n[0] / 255.0, n[1] / 255.0, n[2] / 255.0),
                a.clamp(0.0, 1.0),
            ));
        }
        return None;
    }
    let h = t.strip_prefix('#')?;
    let parse = |x: &str| u8::from_str_radix(x, 16).ok();
    match h.len() {
        6 => {
            let r = parse(&h[0..2])?;
            let g = parse(&h[2..4])?;
            let b = parse(&h[4..6])?;
            Some(((r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0), 1.0))
        }
        3 => {
            let d = |c: u8| {
                let v = (c as char).to_digit(16)? as u8;
                Some((v * 17) as f32 / 255.0)
            };
            let bytes = h.as_bytes();
            Some(((d(bytes[0])?, d(bytes[1])?, d(bytes[2])?), 1.0))
        }
        _ => None,
    }
}

/// 按顶层逗号拆 CSS 多层阴影串（`rgb(255, 255, 255)` 括号里的逗号不算分隔）。
fn split_css_layers(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth <= 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out.into_iter().filter(|x| !x.is_empty()).collect()
}

/// 解析一层 CSS text-shadow：`<color> <x> <y> [blur]`（偏移/模糊以 em 计；px 值忽略）。
fn parse_shadow_segment(seg: &str) -> Option<CssShadow> {
    // 按空白切 token，但 `rgb(...)` 内部带空格/逗号要整段保留
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in seg.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            c if c.is_whitespace() && depth <= 0 => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    let mut color: Option<((f32, f32, f32), f32)> = None;
    let mut lens: Vec<f32> = Vec::new();
    for t in &tokens {
        if color.is_none() && (t.starts_with('#') || t.starts_with("rgb")) {
            color = parse_css_color(t);
            continue;
        }
        if let Some(v) = t
            .strip_suffix("em")
            .and_then(|x| x.trim().parse::<f32>().ok())
        {
            lens.push(v);
        }
    }
    let (rgb, alpha) = color?;
    if lens.len() < 2 {
        return None;
    }
    let blur = if lens.len() >= 3 {
        lens[2].max(0.0)
    } else {
        0.0
    };
    Some(CssShadow {
        rgb,
        alpha,
        dx: lens[0],
        dy: lens[1],
        blur,
    })
}

/// 6.3 `isLightColor`：亮字（亮度 >150）兜底才给柔和黑影。
fn color_is_light(c: &str) -> bool {
    match parse_css_color(c.trim()) {
        Some(((r, g, b), _)) => (0.299 * r + 0.587 * g + 0.114 * b) * 255.0 > 150.0,
        None => true,
    }
}

/// 6.3 `shadowCSS` / `blockShadowCSS` 口径解析文字块 `shadow`（字符串）：
/// - 合法 CSS 串 → 逐层解析（`rgb()/#hex` + em 偏移，可多层）
/// - `"false"` → 无阴影
/// - 空 / `"none"` / 含 `px…` 畸形段 → 6.3 兜底：亮字给柔和黑影（0 .055em .12em + 0 0 .025em），深字不给
/// - 非字符串（bool/数字）→ 不在此解析，走旧 `shv` 硬阴影
fn css_text_shadows(b: &Block) -> Vec<CssShadow> {
    let Some(s) = b.get("shadow").and_then(|v| v.as_str()) else {
        return Vec::new();
    };
    let t = s.trim();
    if t == "false" {
        return Vec::new();
    }
    let segs = split_css_layers(t);
    let unit_broken = |x: &str| {
        let l = x.trim_start().to_lowercase();
        ["px", "em", "rem", "%", "pt"].iter().any(|p| {
            l.starts_with(p)
                && match l[p.len()..].chars().next() {
                    Some(c) => !c.is_alphanumeric() && c != '_',
                    None => true,
                }
        })
    };
    let broken = t.is_empty() || t == "none" || segs.iter().any(|x| unit_broken(x));
    if broken {
        if color_is_light(b.color()) {
            return vec![
                CssShadow {
                    rgb: (0.0, 0.0, 0.0),
                    alpha: 0.62,
                    dx: 0.0,
                    dy: 0.055,
                    blur: 0.12,
                },
                CssShadow {
                    rgb: (0.0, 0.0, 0.0),
                    alpha: 0.34,
                    dx: 0.0,
                    dy: 0.0,
                    blur: 0.025,
                },
            ];
        }
        return Vec::new();
    }
    segs.iter()
        .filter_map(|x| parse_shadow_segment(x))
        .collect()
}

/// 图片扩展名判断（背景/海报是否为静态图）。
pub fn is_image_src(src: &str) -> bool {
    let p = src.trim().trim_end_matches(['/', '\\']).to_lowercase();
    match p.rsplit_once('.') {
        Some((_, ext)) => matches!(
            ext,
            "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif" | "jfif" | "jpe"
        ),
        None => false,
    }
}

/// 解码后的图片位图小缓存（D3，2026-12-25）：draw_image 以前每次调用都从磁盘 WIC 解码整张图
/// （CreateDecoderFromFilename → 转 PBGRA → CreateBitmapFromWicBitmap）；投影/预览每帧重画、
/// 倒计时/通知 20fps 页面每秒 20 次重画静态背景图 → 每帧重复解码 1080p 图（CPU 尖峰 + 每帧 8MB 临时分配）。
/// 按 (渲染目标, 路径, mtime, 文件字节数) 命中复用；位图绑定渲染目标，目标被淘汰/重建时按 rt 清掉。
/// 图片目标框（缓存 key 的一部分）：(框宽取整, 框高取整；0=只给宽按图比例, 模式 0=contain 1=cover)。
type ImgFitKey = (u32, u32, u8);

struct ImgCacheEntry {
    rt: usize,
    path: std::path::PathBuf,
    mtime: Option<std::time::SystemTime>,
    len: u64,
    /// 按绘制框解码缩放（2026-12-28）：320×180 缩略图不再把 1080p 海报整张 8MB 搬进 D2D 位图；
    /// 同一张图不同框尺寸各占一条（key 不同）。
    fit: ImgFitKey,
    /// 位图像素数（w*h），按预算淘汰。
    px: u64,
    bmp: ID2D1Bitmap,
}

/// 淘汰预算（2026-12-28，替代旧「上限 4 张」）：按框缩放后单张只有 0.2~2MB，
/// 30 页各不同海报时旧上限 4 张会被互相挤出 → 每页都重新 WIC 解码。
/// 改为最多 48 条且总像素 ≤ 1600 万（BGRA 约 64MB 封顶）。
const IMG_CACHE_CAP: usize = 48;
const IMG_CACHE_BUDGET_PX: u64 = 16_000_000;

thread_local! {
    static TL_IMG_CACHE: RefCell<Vec<ImgCacheEntry>> = const { RefCell::new(Vec::new()) };
}

fn img_cache_clear_rt(rt_id: usize) {
    TL_IMG_CACHE.with(|c| c.borrow_mut().retain(|e| e.rt != rt_id));
}

#[cfg(test)]
fn img_cache_len() -> usize {
    TL_IMG_CACHE.with(|c| c.borrow().len())
}

#[cfg(test)]
fn img_cache_px_for(path: &Path, fit: ImgFitKey) -> Option<u64> {
    TL_IMG_CACHE.with(|c| {
        c.borrow()
            .iter()
            .rev()
            .find(|e| e.path.as_path() == path && e.fit == fit)
            .map(|e| e.px)
    })
}

#[cfg(test)]
fn write_bmp_24(path: &Path, w: u32, h: u32) {
    let row = (w * 3).div_ceil(4) * 4;
    let size = row * h;
    let mut b: Vec<u8> = Vec::with_capacity(54 + size as usize);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&(54 + size).to_le_bytes());
    b.extend_from_slice(&[0u8; 4]);
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&size.to_le_bytes());
    b.extend_from_slice(&2835i32.to_le_bytes());
    b.extend_from_slice(&2835i32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    b.resize(54 + size as usize, 0x80);
    std::fs::write(path, b).unwrap();
}

/// 把图片文件解码成与 `rt` 绑定的 ID2D1Bitmap（PBGRA 预乘）。
/// `fit = Some((框宽, 框高, cover))` 时先用 WIC 缩到绘制框够用的最小尺寸再建 D2D 位图
/// （cover 取 max 比例，contain 取 min；框高非有限=只按宽缩放；只缩不放，缩放失败退回原尺寸）。
fn decode_image_bitmap(
    rt: &ID2D1RenderTarget,
    wic: &IWICImagingFactory,
    path: &Path,
    fit: Option<(f32, f32, bool)>,
) -> Result<ID2D1Bitmap> {
    let hs = HSTRING::from(path.to_string_lossy().as_ref());
    // SAFETY: HSTRING 本地存活；COM 已初始化。
    let decoder = unsafe {
        wic.CreateDecoderFromFilename(
            PCWSTR::from_raw(hs.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnLoad,
        )
    }
    .map_err(|e| HcError::Invalid(format!("图片解码失败 {}: {e}", path.display())))?;
    // SAFETY: decoder 有效。
    let frame =
        unsafe { decoder.GetFrame(0) }.map_err(|e| HcError::Invalid(format!("GetFrame: {e}")))?;
    // SAFETY: WIC 工厂有效。
    let conv = unsafe { wic.CreateFormatConverter() }
        .map_err(|e| HcError::Invalid(format!("CreateFormatConverter: {e}")))?;
    // SAFETY: frame 有效；目标格式为预乘 BGRA。
    unsafe {
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )
    }
    .map_err(|e| HcError::Invalid(format!("FormatConverter: {e}")))?;
    if let Some((bw, bh, cover)) = fit {
        let (mut iw, mut ih) = (0u32, 0u32);
        // SAFETY: frame 有效；GetSize 写本地。
        let _ = unsafe { frame.GetSize(&mut iw, &mut ih) };
        if iw > 0 && ih > 0 && bw > 0.5 && bh > 0.0 {
            let sx = bw / iw as f32;
            let sy = if bh.is_finite() {
                bh / ih as f32
            } else {
                f32::MAX
            };
            let s = if cover { sx.max(sy) } else { sx.min(sy) };
            if s > 0.0 && s < 0.995 {
                let tw = ((iw as f32) * s).ceil().clamp(1.0, iw as f32) as u32;
                let th = ((ih as f32) * s).ceil().clamp(1.0, ih as f32) as u32;
                // SAFETY: conv/scaler 本地有效；FANT 只缩不放，够缩略图/预览用。
                if let Ok(scaler) = unsafe { wic.CreateBitmapScaler() } {
                    if unsafe { scaler.Initialize(&conv, tw, th, WICBitmapInterpolationModeFant) }
                        .is_ok()
                    {
                        if let Ok(bmp) = unsafe { rt.CreateBitmapFromWicBitmap(&scaler, None) } {
                            return Ok(bmp);
                        }
                    }
                }
                // 缩放路径失败就退回原尺寸解码，不影响出图
            }
        }
    }
    // SAFETY: rt 处于 Draw 阶段；转换器只读。
    let bmp: ID2D1Bitmap = unsafe { rt.CreateBitmapFromWicBitmap(&conv, None) }
        .map_err(|e| HcError::Invalid(format!("CreateBitmapFromWicBitmap: {e}")))?;
    Ok(bmp)
}

/// 解码图片画进像素框；`cover`=铺满裁切（背景），否则 `object-fit:contain`；`bh<=0` 时按图比例算高。失败不致命。
#[allow(clippy::too_many_arguments)]
fn draw_image(
    rt: &ID2D1RenderTarget,
    wic: &IWICImagingFactory,
    path: &Path,
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
    cover: bool,
) -> Result<()> {
    let rt_id = rt.as_raw() as usize;
    // 目标框进 key/解码：同一张海报在 320×180 缩略图、960×540 预览、1920×1080 投屏各自按够用尺寸解码。
    let fit_key: ImgFitKey = if bw > 0.0 {
        if bh > 0.0 {
            (
                bw.round().max(1.0) as u32,
                bh.round().max(1.0) as u32,
                if cover { 1 } else { 0 },
            )
        } else {
            (bw.round().max(1.0) as u32, 0, 0)
        }
    } else {
        (0, 0, if cover { 1 } else { 0 })
    };
    let fit_target = if fit_key.0 > 0 {
        let h = if fit_key.1 > 0 {
            fit_key.1 as f32
        } else {
            f32::MAX
        };
        Some((fit_key.0 as f32, h, fit_key.2 == 1))
    } else {
        None
    };
    // 文件元信息进 key：同名文件被替换（mtime/大小变）→ 不会命中旧图。
    let (mtime, len) = std::fs::metadata(path)
        .map(|m| (m.modified().ok(), m.len()))
        .unwrap_or((None, 0));
    let hit: Option<ID2D1Bitmap> = TL_IMG_CACHE.with(|cell| {
        let mut g = cell.borrow_mut();
        let pos = g.iter().position(|e| {
            e.rt == rt_id
                && e.path.as_path() == path
                && e.mtime == mtime
                && e.len == len
                && e.fit == fit_key
        })?;
        let e = g.remove(pos);
        let b = e.bmp.clone();
        g.push(e);
        Some(b)
    });
    let bmp: ID2D1Bitmap = match hit {
        Some(b) => b,
        None => {
            let b = decode_image_bitmap(rt, wic, path, fit_target)?;
            // SAFETY: b 刚创建，有效。
            let psz = unsafe { b.GetPixelSize() };
            let px = psz.width as u64 * psz.height as u64;
            TL_IMG_CACHE.with(|cell| {
                let mut g = cell.borrow_mut();
                g.retain(|e| {
                    !(e.rt == rt_id
                        && e.path.as_path() == path
                        && e.mtime == mtime
                        && e.len == len
                        && e.fit == fit_key)
                });
                g.push(ImgCacheEntry {
                    rt: rt_id,
                    path: path.to_path_buf(),
                    mtime,
                    len,
                    fit: fit_key,
                    px,
                    bmp: b.clone(),
                });
                while g.len() > 1
                    && (g.len() > IMG_CACHE_CAP
                        || g.iter().map(|e| e.px).sum::<u64>() > IMG_CACHE_BUDGET_PX)
                {
                    g.remove(0);
                }
            });
            b
        }
    };
    // SAFETY: bmp 有效。
    let sz = unsafe { bmp.GetPixelSize() };
    let (iw, ih) = (sz.width as f32, sz.height as f32);
    if iw <= 0.0 || ih <= 0.0 || bw <= 0.0 {
        return Ok(());
    }
    let bh = if bh > 0.0 { bh } else { bw * ih / iw };
    let scale = if cover {
        (bw / iw).max(bh / ih)
    } else {
        (bw / iw).min(bh / ih)
    };
    let (dw, dh) = (iw * scale, ih * scale);
    let dx = bx + (bw - dw) / 2.0;
    let dy = by + (bh - dh) / 2.0;
    let rect = D2D_RECT_F {
        left: dx,
        top: dy,
        right: dx + dw,
        bottom: dy + dh,
    };
    // SAFETY: bmp/rect 本地有效。
    unsafe {
        rt.DrawBitmap(
            &bmp,
            Some(&rect),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        )
    };
    Ok(())
}

/// 叠加图片层（旧 `.ovl`：`pageImages[i]`，坐标/宽高为舞台百分比，object-fit:contain）。
fn draw_overlay(
    rt: &ID2D1RenderTarget,
    wic: &IWICImagingFactory,
    doc: &RenderDoc,
    sw: f32,
    sh: f32,
    assets_root: Option<&Path>,
) -> Result<()> {
    for b in &doc.images {
        if b.src().is_empty() {
            continue;
        }
        let (bx, by) = (b.x() / 100.0 * sw, b.y() / 100.0 * sh);
        let (bw, bh) = (b.w() / 100.0 * sw, b.h() / 100.0 * sh);
        if let Some(path) = resolve_image(assets_root, b.src()) {
            // 图缺失/坏图跳过，不拖垮整页
            let _ = draw_image(rt, wic, &path, bx, by, bw, bh, false);
        }
    }
    Ok(())
}

/// 6.3 形状块字段（fill/border/fillA/borderA/borderColor/radius）——旧 `pageBlockHTML` 的 `.fbshape`。
fn has_shape_63(b: &Block) -> bool {
    b.get("fill").is_some()
        || b.get("border").is_some()
        || b.get("fillA").is_some()
        || b.get("borderA").is_some()
}

/// 6.3 形状块：`fill/fillA` 底色 + `border/borderColor/borderA` 边框（盒内）+ `radius`/`round` 圆角。
fn draw_shape_63(rt: &ID2D1RenderTarget, b: &Block, sw: f32, sh: f32, k: f32) -> Result<()> {
    let bx = b.x() / 100.0 * sw;
    let by = b.y() / 100.0 * sh;
    let bw = (b.w() / 100.0 * sw).max(0.0);
    let bh = (b.h() / 100.0 * sh).max(0.0);
    if bw <= 0.0 || bh <= 0.0 {
        return Ok(());
    }
    let shape = b
        .get("shape")
        .and_then(|v| v.as_str())
        .unwrap_or("rectangle");
    let (rx, ry) = if shape == "round" || shape == "ellipse" {
        (bw / 2.0, bh / 2.0)
    } else {
        // 6.3: radius/19.2 cqw → radius px@1920 = radius * k
        let r = f32_field(b, "radius").unwrap_or(0.0).max(0.0) * k;
        (r.min(bw / 2.0), r.min(bh / 2.0))
    };
    let fill = b.get("fill").and_then(|v| v.as_str()).unwrap_or("").trim();
    if !fill.is_empty() {
        let a = f32_field(b, "fillA").unwrap_or(1.0).clamp(0.0, 1.0);
        let brush = solid(rt, color_f(parse_hex_color(fill), a))?;
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: bx,
                top: by,
                right: bx + bw,
                bottom: by + bh,
            },
            radiusX: rx,
            radiusY: ry,
        };
        // SAFETY: rr/brush 本地有效。
        unsafe { rt.FillRoundedRectangle(&rr, &brush) };
    }
    let border_w = f32_field(b, "border").unwrap_or(0.0).max(0.0) * k;
    let bc = b
        .get("borderColor")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if border_w > 0.0 && !bc.is_empty() {
        let a = f32_field(b, "borderA").unwrap_or(1.0).clamp(0.0, 1.0);
        // CSS border 画在盒内（box-sizing:border-box）：描边中心线内缩半个线宽
        let inset = (border_w / 2.0).min(bw / 2.0).min(bh / 2.0);
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: bx + inset,
                top: by + inset,
                right: bx + bw - inset,
                bottom: by + bh - inset,
            },
            radiusX: (rx - inset).max(0.0),
            radiusY: (ry - inset).max(0.0),
        };
        let brush = solid(rt, color_f(parse_hex_color(bc), a))?;
        // SAFETY: rr/brush 本地有效。
        unsafe {
            rt.DrawRoundedRectangle(
                &rr,
                &brush,
                border_w,
                None::<&windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
            )
        };
    }
    Ok(())
}

/// 自由排版块（旧 `.layer.free .fb`：`left/top/width/height` 均为舞台宽/高百分比）。
fn draw_blocks(
    fonts: &FontRegistry,
    rt: &ID2D1RenderTarget,
    wic: &IWICImagingFactory,
    doc: &RenderDoc,
    sw: f32,
    sh: f32,
    assets_root: Option<&Path>,
) -> Result<()> {
    let k = sw / 1920.0;
    for b in &doc.blocks {
        let bx = b.x() / 100.0 * sw;
        let by = b.y() / 100.0 * sh;
        let bw = b.w() / 100.0 * sw;
        let bh = b.h() / 100.0 * sh;
        // P3-4 块旋转：rotate（度，顺时针）绕块中心；0/缺省不改变换
        let rot = f32_field(b, "rotate").unwrap_or(0.0);
        let rotated = rot.abs() > 0.01;
        if rotated {
            let (sin, cos) = rot.to_radians().sin_cos();
            let cx = bx + bw / 2.0;
            let cy = by + bh / 2.0;
            let m = Matrix3x2 {
                M11: cos,
                M12: sin,
                M21: -sin,
                M22: cos,
                M31: cx - cx * cos + cy * sin,
                M32: cy - cx * sin - cy * cos,
            };
            // SAFETY: m 本地有效，块结束会复位单位矩阵。
            unsafe { rt.SetTransform(&m) };
        }
        match b.kind() {
            "img" => {
                if let Some(path) = resolve_image(assets_root, b.src()) {
                    let bw = if bw > 0.0 { bw } else { sw };
                    let _ = draw_image(rt, wic, &path, bx, by, bw, bh, false);
                }
            }
            "shape" => {
                if has_shape_63(b) {
                    draw_shape_63(rt, b, sw, sh, k)?;
                } else {
                    let shape = b.get("shape").and_then(|v| v.as_str()).unwrap_or("rect");
                    let h_norm = if b.h() > 0.0 {
                        b.h()
                    } else if shape == "line" {
                        2.0
                    } else {
                        12.0
                    };
                    let rect = D2D_RECT_F {
                        left: bx,
                        top: by,
                        right: bx + bw,
                        bottom: by + h_norm / 100.0 * sh,
                    };
                    let alpha = f32_field(b, "opacity").unwrap_or(0.45);
                    let col = if b.color().is_empty() {
                        "#ffffff"
                    } else {
                        b.color()
                    };
                    let radius = match shape {
                        "ellipse" | "round" => {
                            ((rect.right - rect.left).min(rect.bottom - rect.top)) / 2.0
                        }
                        "line" => 0.0,
                        _ => 6.0 * k,
                    };
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: radius,
                        radiusY: radius,
                    };
                    let brush = solid(rt, color_f(parse_hex_color(col), alpha))?;
                    // P3-4 块自定义阴影（shadow/shadowX/shadowY/shadowBlur/shadowColor）
                    if bool_field(b, "shadow", false) {
                        let sx = f32_field(b, "shadowX").unwrap_or(4.0) * k;
                        let sy = f32_field(b, "shadowY").unwrap_or(4.0) * k;
                        let sb = (f32_field(b, "shadowBlur").unwrap_or(4.0)).max(0.0) * k;
                        let sc = parse_hex_color(
                            b.get("shadowColor")
                                .and_then(|v| v.as_str())
                                .unwrap_or("#000000"),
                        );
                        for (lx, ly, sa) in [
                            (0.0_f32, 0.0_f32, 0.20_f32),
                            (-0.6, 0.0, 0.14),
                            (0.6, 0.0, 0.14),
                            (0.0, -0.6, 0.10),
                            (0.0, 0.6, 0.10),
                        ] {
                            let sr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: rect.left + sx + lx * sb,
                                    top: rect.top + sy + ly * sb,
                                    right: rect.right + sx + lx * sb,
                                    bottom: rect.bottom + sy + ly * sb,
                                },
                                radiusX: radius,
                                radiusY: radius,
                            };
                            if let Ok(sbr) = solid(rt, color_f(sc, sa)) {
                                // SAFETY: sr/sbr 本地有效。
                                unsafe { rt.FillRoundedRectangle(&sr, &sbr) };
                            }
                        }
                    }
                    // SAFETY: rr/brush 本地有效。
                    unsafe { rt.FillRoundedRectangle(&rr, &brush) };
                    // P3-4 形状描边（stroke=线宽 px@1920 / strokeColor）
                    let swidth = f32_field(b, "stroke").unwrap_or(0.0);
                    if swidth > 0.0 {
                        let sc = parse_hex_color(
                            b.get("strokeColor")
                                .and_then(|v| v.as_str())
                                .unwrap_or("#ffffff"),
                        );
                        if let Ok(sbr) = solid(rt, color_f(sc, 1.0)) {
                            // SAFETY: rr/sbr 本地有效。
                            unsafe {
                                rt.DrawRoundedRectangle(
                                    &rr,
                                    &sbr,
                                    swidth * k,
                                    None::<&windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
                                )
                            };
                        }
                    }
                }
            }
            // 动态组件：时间（HH:MM:SS）/ 计时（剩 mm:ss）
            "clock" => {
                let text = hc_base::time::local_hms_ms(doc.now_ms);
                draw_fb_text(fonts, rt, doc, b, &text, sw, sh, bw, k)?;
            }
            "timer" => {
                let total = f32_field(b, "timerSecs").unwrap_or(600.0).round() as i64;
                let started = b
                    .get("timerStart")
                    .and_then(|v| {
                        v.as_f64()
                            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                    })
                    .unwrap_or(doc.now_ms as f64) as i64;
                let left = (total - (doc.now_ms - started).div_euclid(1000)).max(0);
                let text = fmt_mmss(left);
                draw_fb_text(fonts, rt, doc, b, &text, sw, sh, bw, k)?;
            }
            _ => {
                let text = b.text();
                if !text.is_empty() {
                    draw_fb_text(fonts, rt, doc, b, text, sw, sh, bw, k)?;
                }
            }
        }
        if rotated {
            let id = Matrix3x2 {
                M11: 1.0,
                M12: 0.0,
                M21: 0.0,
                M22: 1.0,
                M31: 0.0,
                M32: 0.0,
            };
            // SAFETY: 复位为单位变换。
            unsafe { rt.SetTransform(&id) };
        }
    }
    Ok(())
}

/// 秒数 → `MM:SS`（旧倒计时/计时器口径；分可超两位）。
pub fn fmt_mmss(secs: i64) -> String {
    let s = secs.max(0);
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// 画一个 `.fb` 文字块（静态文本 / clock / timer 共用）：对齐、字体、字号、行高、粗体、阴影。
#[allow(clippy::too_many_arguments)]
fn draw_fb_text(
    fonts: &FontRegistry,
    rt: &ID2D1RenderTarget,
    doc: &RenderDoc,
    b: &Block,
    text: &str,
    sw: f32,
    sh: f32,
    bw: f32,
    k: f32,
) -> Result<()> {
    let col = if b.color().is_empty() {
        doc.style.color_or()
    } else {
        b.color()
    };
    // 旧 `.layer.free .fb` 默认阴影 0.9/0.95；块里 `shadow:false` 关掉；
    // P3-4：块可自定义阴影（shadowColor/shadowX/shadowY/shadowBlur），此时内置硬阴影让位。
    let has_custom_shadow = b.get("shadowBlur").is_some()
        || b.get("shadowX").is_some()
        || b.get("shadowY").is_some()
        || b.get("shadowColor").is_some();
    let css_layers = css_text_shadows(b);
    // 6.3 数据里 `shadow` 一律是字符串（CSS 串 / "none" / "false"）→ 只走 css_layers；
    // 布尔 shadow（新版编辑器写入 true/false）才走旧 0.9 硬阴影。
    let shv = if b.get("shadow").and_then(|v| v.as_str()).is_some() {
        0.0
    } else if bool_field(b, "shadow", true) && !has_custom_shadow {
        0.9
    } else {
        0.0
    };
    let runs = b.runs();
    let layout = text::block_layout(fonts, doc, b, text, sw, bw)?;
    // 6.3 文字块定位：单行缩字块按 align 对齐（可溢出块宽）、valign:"middle" 在块高内垂直居中
    let (bx, by) = text::block_origin(b, text, &layout, sw, sh);
    // CSS text-shadow 的 em = 该块渲染字号（单行缩字块用缩后的字号）
    let em = text::one_line_fs(b, text).unwrap_or_else(|| if b.fs() > 0.0 { b.fs() } else { 4.0 })
        * sw
        / 100.0;
    let css_pass = |rt: &ID2D1RenderTarget| -> Result<()> {
        for s in &css_layers {
            let px = bx + s.dx * em;
            let py = by + s.dy * em;
            if s.blur > 0.0 {
                // CSS blur-radius → 高斯 sigma = blur/2（draw_gauss_shadow 内 sigma = blur_px*0.5 同口径）
                let _ =
                    draw_gauss_shadow(rt, &layout, px, py, s.alpha, s.blur * em, 0.0, 0.0, s.rgb);
            } else {
                draw_layout(rt, &layout, px, py, k, 0.0, s.rgb, s.alpha)?;
            }
        }
        Ok(())
    };
    // P7-8：块描边——沿 8 个方向先画描边色副本（在阴影之后、正常文字之前）
    let outline = f32_field(b, "outline").unwrap_or(0.0);
    let outline_rgb = parse_hex_color(
        b.get("outlineColor")
            .and_then(|v| v.as_str())
            .unwrap_or("#000000"),
    );
    // P3-4 自定义高斯软阴影（真高斯卷积）：shadowColor / shadowX / shadowY / shadowBlur
    let custom_shadow = |rt: &ID2D1RenderTarget| -> Result<()> {
        if !has_custom_shadow || !bool_field(b, "shadow", true) {
            return Ok(());
        }
        let srgb = parse_hex_color(
            b.get("shadowColor")
                .and_then(|v| v.as_str())
                .unwrap_or("#000000"),
        );
        let sx = b
            .get("shadowX")
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            })
            .unwrap_or(0.0) as f32
            * k;
        let sy = b
            .get("shadowY")
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            })
            .unwrap_or(3.0) as f32
            * k;
        let blur = (b
            .get("shadowBlur")
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            })
            .unwrap_or(3.0) as f32)
            .max(0.1)
            * k;
        draw_gauss_shadow(rt, &layout, bx, by, 1.0, blur, sx, sy, srgb)
    };
    let outline_pass = |rt: &ID2D1RenderTarget| -> Result<()> {
        if outline > 0.0 {
            let d = outline * k;
            for (dx, dy) in [
                (-1.0_f32, -1.0_f32),
                (0.0, -1.0),
                (1.0, -1.0),
                (-1.0, 0.0),
                (1.0, 0.0),
                (-1.0, 1.0),
                (0.0, 1.0),
                (1.0, 1.0),
            ] {
                draw_layout(
                    rt,
                    &layout,
                    bx + dx * d,
                    by + dy * d,
                    k,
                    0.0,
                    outline_rgb,
                    1.0,
                )?;
            }
        }
        Ok(())
    };
    let has_run_color = runs.iter().any(|r| r.color.is_some());
    if !has_run_color {
        css_pass(rt)?;
        custom_shadow(rt)?;
        outline_pass(rt)?;
        return draw_layout(rt, &layout, bx, by, k, shv, parse_hex_color(col), 1.0);
    }
    // P7-8：逐字颜色——先黑阴影 + 描边（不带 DrawingEffect），再给带 color 的 run 设 DrawingEffect 后画正文。
    // （字号/粗体/字体在 `build_layout` 里已按 run 设过；这里只补颜色。）
    if shv > 0.0 {
        let far = solid(rt, color_f((0.0, 0.0, 0.0), shv))?;
        let near = solid(rt, color_f((0.0, 0.0, 0.0), (shv + 0.1).min(1.0)))?;
        // SAFETY: layout/brush 本地有效。
        unsafe {
            rt.DrawTextLayout(
                D2D_POINT_2F {
                    x: bx,
                    y: by + 3.0 * k,
                },
                &layout,
                &far,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            rt.DrawTextLayout(
                D2D_POINT_2F { x: bx, y: by },
                &layout,
                &near,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
    }
    css_pass(rt)?;
    custom_shadow(rt)?;
    outline_pass(rt)?;
    // 每个带颜色的 run 建一支纯色笔刷挂到对应 utf16 区间（runs 拼出整段，偏移按顺序累加）
    let mut brushes: Vec<ID2D1SolidColorBrush> = Vec::new();
    let mut effects: Vec<windows::core::IUnknown> = Vec::new();
    let mut start: u32 = 0;
    for run in &runs {
        let len = run.text.encode_utf16().count() as u32;
        if len == 0 {
            continue;
        }
        if let Some(c) = &run.color {
            if let Ok(br) = solid(rt, color_f(parse_hex_color(c), 1.0)) {
                if let Ok(unk) = br.cast::<windows::core::IUnknown>() {
                    // SAFETY: 区间落在 layout 文本内（runs 与 text 对齐）；brush/unk 活到函数结束之后。
                    let _ = unsafe {
                        layout.SetDrawingEffect(
                            &unk,
                            DWRITE_TEXT_RANGE {
                                startPosition: start,
                                length: len,
                            },
                        )
                    };
                    effects.push(unk);
                    brushes.push(br);
                }
            }
        }
        start += len;
    }
    let brush = solid(rt, color_f(parse_hex_color(col), 1.0))?;
    // SAFETY: layout/brush 本地有效；effects/brushes 在绘制完成前保持存活。
    unsafe {
        rt.DrawTextLayout(
            D2D_POINT_2F { x: bx, y: by },
            &layout,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
    }
    drop(effects);
    drop(brushes);
    Ok(())
}
/// 倒计时页（旧 `.layer.mid-pos`：垂直居中，`.cd-lbl` + `.cd` 大字 `MM:SS`）。
fn draw_countdown(
    fonts: &FontRegistry,
    rt: &ID2D1RenderTarget,
    doc: &RenderDoc,
    sw: f32,
    sh: f32,
) -> Result<()> {
    let style = &doc.style;
    let k = sw / 1920.0;
    let fsr = 9.0 * style.scale_or(); // 旧 `--fsr = 9 * st.scale`
    let max_w = sw * TEXT_AREA_W;
    let left = (sw - max_w) / 2.0;
    let font = style.font_or();
    let color = parse_hex_color(style.color_or());

    let lbl_fs = fsr * 0.5;
    let lbl = text::build_layout(
        fonts,
        "离聚会开始还有",
        font,
        lbl_fs,
        sw,
        false,
        1.2,
        "center",
        max_w,
        &[],
    )?;
    let lbl_info = text::layout_info(&lbl, lbl_fs * sw / 100.0)?;

    let big_fs = fsr * 1.9;
    let time_text = fmt_mmss(doc.countdown_secs.unwrap_or(0));
    let big = text::build_layout(
        fonts,
        &time_text,
        font,
        big_fs,
        sw,
        true,
        1.2,
        "center",
        max_w,
        &[],
    )?;
    let big_info = text::layout_info(&big, big_fs * sw / 100.0)?;

    let gap = 6.0 * k; // margin-bottom:6px
    let total = lbl_info.height + gap + big_info.height;
    let top = ((sh - total) / 2.0).max(0.0);
    draw_layout(rt, &lbl, left, top, k, 0.9, (1.0, 1.0, 1.0), 0.85)?;
    draw_layout(
        rt,
        &big,
        left,
        top + lbl_info.height + gap,
        k,
        0.9,
        color,
        1.0,
    )
}

/// 通知跑马灯（旧 `#noticeEl`：底栏 10.7cqw 黑条 rgba(0,0,0,.84) + 顶部 1px 白线 24%；
/// 白字 5.6cqw 粗体自右向左循环：translateX(cw) → translateX(-tw)，speed=max(cw*0.12,90)px/s，
/// dur=max(6500, dist/speed*1000)）。
fn draw_notice(
    fonts: &FontRegistry,
    rt: &ID2D1RenderTarget,
    doc: &RenderDoc,
    sw: f32,
    sh: f32,
) -> Result<()> {
    let Some(n) = &doc.notice else {
        return Ok(());
    };
    if !n.is_active(doc.now_ms) {
        return Ok(());
    }
    let k = sw / 1920.0;
    let bar_h = 0.107 * sw;
    let bar_top = sh - bar_h;
    fill_rect(
        rt,
        D2D_RECT_F {
            left: 0.0,
            top: bar_top,
            right: sw,
            bottom: sh,
        },
        color_f((0.0, 0.0, 0.0), 0.84),
    )?;
    fill_rect(
        rt,
        D2D_RECT_F {
            left: 0.0,
            top: bar_top,
            right: sw,
            bottom: bar_top + k,
        },
        color_f((1.0, 1.0, 1.0), 0.24),
    )?;

    let fs = 5.6; // cqw
    let font_px = fs * sw / 100.0;
    let layout = text::build_layout(
        fonts,
        &n.text,
        "Microsoft YaHei",
        fs,
        sw,
        true,
        1.2,
        "left",
        sw * 100.0,
        &[],
    )?;
    let info = text::layout_info(&layout, font_px)?;
    let tw = info.width;
    let cw = sw;
    let dist = cw + tw;
    let speed = (cw * 0.12).max(90.0);
    let dur = ((dist / speed) * 1000.0).max(6500.0);
    let start = n.until_ms - hc_model::notice::NOTICE_TTL_MS;
    let elapsed = ((doc.now_ms - start) as f32).rem_euclid(dur);
    let tx = cw - dist * (elapsed / dur);
    let ty = bar_top + (bar_h - info.height) / 2.0;
    draw_layout(rt, &layout, tx, ty, k, 0.95, (1.0, 1.0, 1.0), 1.0)
}

/// 外部（hc-media 解码）注入的视频帧：舞台背景帧 / 视频节目帧。
#[derive(Default, Clone, Copy)]
pub struct VideoFrames<'a> {
    pub bg: Option<&'a BgraBitmap>,
    pub item: Option<&'a BgraBitmap>,
}

/// 视频帧上传缓存：每个槽位（0=背景 / 1=节目）在当前渲染目标上保留一张 `ID2D1Bitmap`，
/// 后续帧同尺寸时只 `CopyFromMemory` 覆盖像素，不再每帧新建 WIC 位图 + D2D 位图（P5-11）。
struct VideoBmp {
    rt: usize,
    w: u32,
    h: u32,
    bmp: ID2D1Bitmap,
}

thread_local! {
    static TL_VIDEO_BMP: RefCell<[Option<VideoBmp>; 2]> = const { RefCell::new([None, None]) };
}

/// 换了渲染目标（离屏目标重建 / 投影窗目标重建）时丢弃视频位图缓存（D2D 位图与目标绑定）。
fn invalidate_video_bitmaps() {
    TL_VIDEO_BMP.with(|cell| {
        let mut g = cell.borrow_mut();
        g[0] = None;
        g[1] = None;
    });
}

/// 拿到（必要时创建/更新）当前帧对应的 D2D 位图：同目标同尺寸复用槽位缓存的位图。
fn video_bitmap(rt: &ID2D1RenderTarget, frame: &BgraBitmap, slot: usize) -> Result<ID2D1Bitmap> {
    let rt_id = rt.as_raw() as usize;
    let pitch = frame.w * 4;
    let src = frame.data.as_ptr() as *const core::ffi::c_void;
    TL_VIDEO_BMP.with(|cell| {
        let mut g = cell.borrow_mut();
        let entry = &mut g[slot % 2];
        if let Some(v) = entry.as_ref() {
            if v.rt == rt_id && v.w == frame.w && v.h == frame.h {
                let rect = D2D_RECT_U {
                    left: 0,
                    top: 0,
                    right: frame.w,
                    bottom: frame.h,
                };
                // SAFETY: rect 不超出位图；frame.data 长度 = w*h*4，pitch 正确。
                unsafe { v.bmp.CopyFromMemory(Some(&rect), src, pitch) }
                    .map_err(|e| HcError::Invalid(format!("video CopyFromMemory: {e}")))?;
                return Ok(v.bmp.clone());
            }
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U {
            width: frame.w,
            height: frame.h,
        };
        // SAFETY: size/pitch/data 与 frame 一致；CreateBitmap 会拷贝源数据。
        let bmp = unsafe { rt.CreateBitmap(size, Some(src), pitch, &props) }
            .map_err(|e| HcError::Invalid(format!("video CreateBitmap: {e}")))?;
        *entry = Some(VideoBmp {
            rt: rt_id,
            w: frame.w,
            h: frame.h,
            bmp: bmp.clone(),
        });
        Ok(bmp)
    })
}

/// 把一张内存 BGRA 位图画进像素框：`cover`=铺满裁切（背景），否则 contain 等比缩放（节目/叠加）。
/// `slot` 用于选视频位图缓存槽位（0=背景 1=节目）。
#[allow(clippy::too_many_arguments)]
fn draw_mem_bitmap(
    rt: &ID2D1RenderTarget,
    frame: &BgraBitmap,
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
    cover: bool,
    slot: usize,
) -> Result<()> {
    if frame.w == 0 || frame.h == 0 || bw <= 0.0 || bh <= 0.0 {
        return Ok(());
    }
    let bmp = video_bitmap(rt, frame, slot)?;
    let (iw, ih) = (frame.w as f32, frame.h as f32);
    let scale = if cover {
        (bw / iw).max(bh / ih)
    } else {
        (bw / iw).min(bh / ih)
    };
    let (dw, dh) = (iw * scale, ih * scale);
    let (dx, dy) = (bx + (bw - dw) / 2.0, by + (bh - dh) / 2.0);
    let rect = D2D_RECT_F {
        left: dx,
        top: dy,
        right: dx + dw,
        bottom: dy + dh,
    };
    // SAFETY: bmp/rect 本地有效；超界部分由渲染目标自动裁切（cover）。
    unsafe {
        rt.DrawBitmap(
            &bmp,
            Some(&rect),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        )
    };
    Ok(())
}

/// 在给定渲染目标上画完整的一页（离屏位图与 HWND 投影窗共用同一套绘制，docs/05 §10）。
/// `opts.skip_bg` 时只画叠在背景之上的层（压暗遮罩 → 叠加图片 → 块/正文/标题/倒计时/通知），
/// `opts.alpha_canvas` 时清屏为全透明（视频页叠加层，见 `StageRenderer::render_overlay_bitmap`）。
#[allow(clippy::too_many_arguments)]
fn draw_doc(
    fonts: &FontRegistry,
    rt: &ID2D1RenderTarget,
    wic: &IWICImagingFactory,
    doc: &RenderDoc,
    sw: f32,
    sh: f32,
    assets_root: Option<&Path>,
    frames: VideoFrames<'_>,
    opts: DrawOpts,
) -> Result<()> {
    let clear = if opts.alpha_canvas {
        color_f((0.0, 0.0, 0.0), 0.0)
    } else {
        color_f(parse_hex_color(&doc.bg_color), 1.0)
    };
    // SAFETY: 颜色本地有效。
    unsafe {
        rt.Clear(Some(&clear));
    }
    if !opts.skip_bg {
        // 背景视频帧（z-index 0，object-fit:cover）
        if let Some(f) = frames.bg {
            draw_mem_bitmap(rt, f, 0.0, 0.0, sw, sh, true, 0)?;
        } else {
            // 无实时视频帧时（控制台预览/页墙、投影未播放）画静态背景：
            // 图片背景画图本身；视频背景画其海报（pageBgThumbs / bgThumb）。
            let bg_src = doc.bg.trim();
            if !bg_src.is_empty() {
                let poster = if is_image_src(bg_src) {
                    bg_src.to_string()
                } else {
                    doc.bg_poster.trim().to_string()
                };
                if !poster.is_empty() {
                    if let Some(p) = resolve_image(assets_root, &poster) {
                        let _ = draw_image(rt, wic, &p, 0.0, 0.0, sw, sh, true);
                    }
                }
            }
        }
        if doc.dim > 0.0 {
            fill_rect(
                rt,
                D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: sw,
                    bottom: sh,
                },
                color_f((0.0, 0.0, 0.0), doc.dim),
            )?;
        }

        // 叠加图片（z-index 1：压暗之上、文字之下）
        draw_overlay(rt, wic, doc, sw, sh, assets_root)?;

        // 视频节目帧（旧 #vidEl：object-fit:contain + 黑底，不压暗）
        if doc.is_video {
            if let Some(f) = frames.item {
                fill_rect(
                    rt,
                    D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: sw,
                        bottom: sh,
                    },
                    color_f((0.0, 0.0, 0.0), 1.0),
                )?;
                draw_mem_bitmap(rt, f, 0.0, 0.0, sw, sh, false, 1)?;
            }
        }
    } else if doc.dim > 0.0 {
        // 叠加层也要带压暗（视频帧之上、文字之下）；背景图/视频本体不画
        fill_rect(
            rt,
            D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: sw,
                bottom: sh,
            },
            color_f((0.0, 0.0, 0.0), doc.dim),
        )?;
        draw_overlay(rt, wic, doc, sw, sh, assets_root)?;
    }

    let max_w = sw * TEXT_AREA_W;
    let left = (sw - max_w) / 2.0;

    // 自由排版块（有 blocks 的页面）
    if !doc.blocks.is_empty() {
        draw_blocks(fonts, rt, wic, doc, sw, sh, assets_root)?;
    }

    // 正文（贴底）
    let body = doc.lines.join("\n");
    if !body.is_empty() {
        let style = &doc.style;
        let fs = style.fs_or();
        let layout = text::build_layout(
            fonts,
            &body,
            style.font_or(),
            fs,
            sw,
            style.bold_or(),
            style.line_height_or(),
            style.align_or(),
            max_w,
            &[],
        )?;
        let info = text::layout_info(&layout, fs * sw / 100.0)?;
        let top = sh * (1.0 - LAYER_PAD_BOTTOM) - info.height;
        draw_text_block_with_layout(rt, style, &layout, info, sw, (left, top), max_w, true)?;
    }

    // 封面标题（titleOn 时）
    if doc.role == "cover" {
        if let Some(title) = &doc.title {
            let ts = &doc.title_style;
            if ts.title_on_or() && !title.is_empty() {
                let fs = ts.fs_or();
                let layout = text::build_layout(
                    fonts,
                    title,
                    ts.font_or(),
                    fs,
                    sw,
                    ts.bold_or(),
                    ts.line_height_or(),
                    ts.align_or(),
                    max_w,
                    &[],
                )?;
                let info = text::layout_info(&layout, fs * sw / 100.0)?;
                let pos_y_cqw = ts.pos_y_or();
                let top = if pos_y_cqw > 0.0 {
                    pos_y_cqw * sw / 100.0
                } else {
                    sh * (1.0 - LAYER_PAD_BOTTOM) - info.height
                };
                draw_text_block_with_layout(rt, ts, &layout, info, sw, (left, top), max_w, true)?;
            }
        }
    }

    // 倒计时页（mid-pos 垂直居中）
    if doc.item_type == "countdown" {
        draw_countdown(fonts, rt, doc, sw, sh)?;
    }
    // 通知跑马灯（z-index 9，任意页叠加）
    draw_notice(fonts, rt, doc, sw, sh)?;
    Ok(())
}

fn d2d_props(w: u32, h: u32) -> D2D1_RENDER_TARGET_PROPERTIES {
    let _ = (w, h);
    // P10-2 实验：软件光栅（不加载显卡驱动）用于压投影进程内存。
    let ty = if std::env::var("HC_D2D_SOFTWARE")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        windows::Win32::Graphics::Direct2D::D2D1_RENDER_TARGET_TYPE_SOFTWARE
    } else {
        D2D1_RENDER_TARGET_TYPE_DEFAULT
    };
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: ty,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    }
}

struct TlTarget {
    w: u32,
    h: u32,
    bitmap: IWICBitmap,
    rt: ID2D1RenderTarget,
}

thread_local! {
    /// 线程级工厂复用（D2D 工厂/WIC 工厂创建一次用到底；接口非 Send，与 UI 线程绑定）。
    static TL_FACTORIES: RefCell<Option<(IWICImagingFactory, ID2D1Factory)>> = const { RefCell::new(None) };
    /// 线程级离屏目标复用（D2，2026-12-25）：按 (w,h) 分槽的小缓存（最近使用在前）。
    /// 旧实现单槽：投影线程的窗口尺寸目标与提词器截图 1280×720 交替渲染、预览线程的 320×180 与 960×540 交替，
    /// 每次都把对方的 WIC 位图+D2D 渲染目标顶掉重建（8MB 分配 + 目标重建）。
    static TL_TARGET: RefCell<Vec<TlTarget>> = const { RefCell::new(Vec::new()) };
    /// D1：投影窗软件光栅路径（render_hwnd）的整帧 BGRA 复用缓冲 —— 以前每帧 `vec![0u8; w*h*4]`，
    /// 1080p 30fps 就是每秒 250MB 的分配/清零；现在同一线程复用同一块 Vec，只按需 resize。
    static TL_HWND_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// 线程内最多保留的离屏目标尺寸数：投影线程（窗口尺寸 + 提词器 1280×720）、
/// 预览线程（320×180 缩略图 + 960×540 预览/叠加/底图）各 2 种。
const TL_TARGET_MAX: usize = 2;

/// 某个渲染目标要释放/重建前，把它名下绑定的图片缓存、视频位图缓存一并清掉（COM 位图不能跨目标复用）。
fn drop_target_resources(rt: &ID2D1RenderTarget) {
    img_cache_clear_rt(rt.as_raw() as usize);
}

fn factories() -> Result<(IWICImagingFactory, ID2D1Factory)> {
    TL_FACTORIES.with(|cell| {
        if let Some((w, d)) = cell.borrow().as_ref() {
            return Ok((w.clone(), d.clone()));
        }
        // SAFETY: COM 已由 FontRegistry::new 初始化；WIC 工厂是进程内 COM 服务。
        let wic: IWICImagingFactory = unsafe {
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| HcError::Invalid(format!("WIC factory: {e}")))?
        };
        // SAFETY: 单线程工厂，仅本线程使用。
        let d2d: ID2D1Factory = unsafe {
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| HcError::Invalid(format!("D2D1CreateFactory: {e}")))?
        };
        *cell.borrow_mut() = Some((wic.clone(), d2d.clone()));
        Ok((wic, d2d))
    })
}

fn with_target<R>(
    w: u32,
    h: u32,
    f: impl FnOnce(&IWICBitmap, &ID2D1RenderTarget) -> Result<R>,
) -> Result<R> {
    TL_TARGET.with(|cell| {
        let mut guard = cell.borrow_mut();
        match guard.iter().position(|t| t.w == w && t.h == h) {
            Some(i) => {
                if i != 0 {
                    let t = guard.remove(i);
                    guard.insert(0, t);
                }
            }
            None => {
                let (wic, d2d) = factories()?;
                // SAFETY: 参数合法；位图由缓存持有。
                let bitmap = unsafe {
                    wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)
                        .map_err(|e| HcError::Invalid(format!("WIC CreateBitmap: {e}")))?
                };
                let props = d2d_props(w, h);
                // SAFETY: bitmap/props 本地有效。
                let rt = unsafe {
                    d2d.CreateWicBitmapRenderTarget(&bitmap, &props)
                        .map_err(|e| {
                            HcError::Invalid(format!("CreateWicBitmapRenderTarget: {e}"))
                        })?
                };
                guard.insert(0, TlTarget { w, h, bitmap, rt });
                if guard.len() > TL_TARGET_MAX {
                    let dropped = guard.split_off(TL_TARGET_MAX);
                    for t in &dropped {
                        drop_target_resources(&t.rt);
                    }
                    // 视频位图缓存单槽按 rt 校验；目标被淘汰时直接整组失效更简单安全。
                    invalidate_video_bitmaps();
                    drop(dropped);
                }
            }
        }
        let t = guard
            .first()
            .ok_or_else(|| HcError::Invalid("离屏渲染目标未初始化".into()))?;
        f(&t.bitmap, &t.rt)
    })
}

/// 离屏渲染一页 → BGRA（预乘）位图。`w/h` 为输出像素尺寸（恒 16:9）。
/// `assets_root` 用于把图片块/叠加图片的相对路径解析到 `assets/`。
/// 工厂与同尺寸离屏目标在线程内复用（P3-7 性能预算：1080p ≤ 8 ms）。
pub fn render_bitmap(
    fonts: &FontRegistry,
    doc: &RenderDoc,
    w: u32,
    h: u32,
    assets_root: Option<&Path>,
    frames: VideoFrames<'_>,
) -> Result<BgraBitmap> {
    render_bitmap_with_opts(fonts, doc, w, h, assets_root, frames, DrawOpts::default())
}

/// 带选项的离屏渲染（W3）：`alpha_canvas` 时清屏全透明 + 灰度文字抗锯齿（叠加层）；其余同 `render_bitmap`。
pub fn render_bitmap_with_opts(
    fonts: &FontRegistry,
    doc: &RenderDoc,
    w: u32,
    h: u32,
    assets_root: Option<&Path>,
    frames: VideoFrames<'_>,
    opts: DrawOpts,
) -> Result<BgraBitmap> {
    let mut data: Vec<u8> = Vec::new();
    render_bitmap_into(fonts, doc, w, h, assets_root, frames, opts, &mut data)?;
    Ok(BgraBitmap { w, h, data })
}

/// D1（2026-12-25）：离屏渲染一页写进调用方给的缓冲（不新分配返回 Vec）。
/// `render_bitmap` 的返回型调用方各自拿独立 Vec；`render_hwnd` 的软件光栅路径每帧复用 `TL_HWND_BUF`。
#[allow(clippy::too_many_arguments)]
fn render_bitmap_into(
    fonts: &FontRegistry,
    doc: &RenderDoc,
    w: u32,
    h: u32,
    assets_root: Option<&Path>,
    frames: VideoFrames<'_>,
    opts: DrawOpts,
    data: &mut Vec<u8>,
) -> Result<()> {
    if w == 0 || h == 0 {
        return Err(HcError::Invalid("位图尺寸不能为 0".into()));
    }
    let sw = w as f32;
    let sh = h as f32;
    let (wic, _d2d) = factories()?;
    with_target(w, h, |bitmap, rt| {
        // SAFETY: BeginDraw/EndDraw 成对调用；透明画布用灰度抗锯齿避免 ClearType 彩边。
        unsafe {
            rt.SetTextAntialiasMode(if opts.alpha_canvas {
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
            } else {
                D2D1_TEXT_ANTIALIAS_MODE_DEFAULT
            });
            rt.BeginDraw();
        }
        let draw_res = draw_doc(fonts, rt, &wic, doc, sw, sh, assets_root, frames, opts);
        // SAFETY: 与 BeginDraw 配对；无论绘制是否出错都收尾。
        let end_res = unsafe { rt.EndDraw(None, None) };
        draw_res?;
        end_res.map_err(|e| HcError::Invalid(format!("EndDraw: {e}")))?;
        let need = (w as usize) * (h as usize) * 4;
        if data.len() != need {
            data.resize(need, 0);
        }
        let rect = WICRect {
            X: 0,
            Y: 0,
            Width: w as i32,
            Height: h as i32,
        };
        // SAFETY: data 长度 = stride*h，rect 合法。
        unsafe {
            bitmap
                .CopyPixels(&rect, w * 4, data.as_mut_slice())
                .map_err(|e| HcError::Invalid(format!("WIC CopyPixels: {e}")))?;
        }
        Ok(())
    })
}
struct HwndTarget {
    hwnd: isize,
    w: u32,
    h: u32,
    rt: ID2D1HwndRenderTarget,
}

thread_local! {
    /// 投影窗渲染目标缓存（P5-11）：同一窗口同尺寸复用 HWND 目标（D2D 工厂也走 `factories()` 复用），
    /// 不再每帧重建；窗口尺寸变化 / EndDraw 失败时重建。
    static TL_HWND_TARGET: RefCell<Option<HwndTarget>> = const { RefCell::new(None) };
}

fn clear_hwnd_target() {
    TL_HWND_TARGET.with(|c| {
        if let Some(old) = c.borrow_mut().take() {
            drop_target_resources(&old.rt);
        }
    });
    invalidate_video_bitmaps();
}

fn hwnd_target(hwnd: isize, w: u32, h: u32) -> Result<ID2D1HwndRenderTarget> {
    TL_HWND_TARGET.with(|cell| {
        let mut g = cell.borrow_mut();
        if let Some(t) = g.as_ref() {
            if t.hwnd == hwnd && t.w == w && t.h == h {
                return Ok(t.rt.clone());
            }
        }
        if let Some(old) = g.take() {
            drop_target_resources(&old.rt);
        }
        invalidate_video_bitmaps();
        let (_wic, d2d) = factories()?;
        let props = d2d_props(w, h);
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: HWND(hwnd as *mut core::ffi::c_void),
            pixelSize: D2D_SIZE_U {
                width: w,
                height: h,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: props/hwnd_props 本地有效；hwnd 由调用方保证是存活窗口。
        let rt = unsafe { d2d.CreateHwndRenderTarget(&props, &hwnd_props) }
            .map_err(|e| HcError::Invalid(format!("CreateHwndRenderTarget: {e}")))?;
        *g = Some(HwndTarget {
            hwnd,
            w,
            h,
            rt: rt.clone(),
        });
        Ok(rt)
    })
}

/// 投影窗直画：在目标窗口客户区用 Direct2D 画一页（docs/03 §1.6，D3D 无关）。
/// P5-11：D2D/WIC 工厂与 HWND 渲染目标在线程内复用，视频帧用持久位图 `CopyFromMemory` 上传。
/// D1：与 `blit_bgra_slice` 同一实现，但像素数组由调用方借出（`render_hwnd` 用线程复用缓冲，不每帧分配）。
fn blit_bgra_slice(hwnd: isize, w: u32, h: u32, data: &[u8]) -> Result<()> {
    use windows::Win32::Graphics::Gdi::{
        GetDC, ReleaseDC, StretchDIBits, BITMAPINFO, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
    };
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader.biSize =
        std::mem::size_of::<windows::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w as i32;
    bi.bmiHeader.biHeight = -(h as i32); // top-down DIB
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB.0;
    let target = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: hwnd 由调用方保证为存活窗口；GetDC/ReleaseDC 成对；data 在调用期间存活。
    unsafe {
        let hdc = GetDC(target);
        if hdc.is_invalid() {
            return Err(HcError::Invalid("GetDC 失败".into()));
        }
        let scan = StretchDIBits(
            hdc,
            0,
            0,
            w as i32,
            h as i32,
            0,
            0,
            w as i32,
            h as i32,
            Some(data.as_ptr() as *const core::ffi::c_void),
            &bi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        let _ = ReleaseDC(target, hdc);
        if scan == 0 {
            return Err(HcError::Invalid("StretchDIBits 失败".into()));
        }
    }
    Ok(())
}

pub fn render_hwnd(
    fonts: &FontRegistry,
    hwnd: isize,
    doc: &RenderDoc,
    w: u32,
    h: u32,
    assets_root: Option<&Path>,
    frames: VideoFrames<'_>,
) -> Result<()> {
    if hwnd == 0 || w == 0 || h == 0 {
        return Err(HcError::Invalid("窗口句柄或尺寸无效".into()));
    }
    // P10-2：默认走 WIC 离屏位图（软件光栅）+ GDI StretchDIBits 贴到窗口，避开 HWND 目标的
    // 显卡驱动/合成层常驻（实测内存可降约 60–90MB）。HC_D2D_HWND=1 可退回旧 HWND 直画路径。
    let use_hwnd_target = std::env::var("HC_D2D_HWND")
        .map(|v| v == "1")
        .unwrap_or(false);
    if !use_hwnd_target {
        // D1：复用线程内整帧缓冲（1080p 8.3MB/帧，30fps 不再每秒分配 250MB）；仍走同一
        // render_bitmap_into → 与 render_bitmap 输出逐像素一致。
        return TL_HWND_BUF.with(|cell| {
            let mut buf = cell.borrow_mut();
            render_bitmap_into(
                fonts,
                doc,
                w,
                h,
                assets_root,
                frames,
                DrawOpts::default(),
                &mut buf,
            )?;
            blit_bgra_slice(hwnd, w, h, &buf)
        });
    }
    // SAFETY: COM 已由 FontRegistry::new 初始化；工厂在线程内复用。
    let (wic, _d2d) = factories()?;
    let rt = hwnd_target(hwnd, w, h)?;
    // SAFETY: BeginDraw/EndDraw 成对调用。
    unsafe {
        rt.BeginDraw();
    }
    let draw_res = draw_doc(
        fonts,
        &rt,
        &wic,
        doc,
        w as f32,
        h as f32,
        assets_root,
        frames,
        DrawOpts::default(),
    );
    // SAFETY: 与 BeginDraw 配对。
    let end_res = unsafe { rt.EndDraw(None, None) };
    if let Err(e) = end_res {
        clear_hwnd_target();
        return Err(HcError::Invalid(format!("HWND EndDraw: {e}")));
    }
    draw_res
}
#[cfg(test)]
mod tests {
    use super::*;
    use hc_model::Style;
    use serde_json::json;

    fn base_doc() -> RenderDoc {
        let mut style = Style::default_body();
        style.shadow = Some(serde_json::Number::from(0));
        RenderDoc {
            style,
            bg_color: "#000000".into(),
            ..Default::default()
        }
    }

    fn pix(bmp: &BgraBitmap, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * bmp.w + x) * 4) as usize;
        [
            bmp.data[i],
            bmp.data[i + 1],
            bmp.data[i + 2],
            bmp.data[i + 3],
        ]
    }

    fn block(v: serde_json::Value) -> Block {
        Block::from_value(v).unwrap()
    }

    #[test]
    fn parse_hex_colors() {
        assert_eq!(parse_hex_color("#ffffff"), (1.0, 1.0, 1.0));
        assert_eq!(parse_hex_color("#000000"), (0.0, 0.0, 0.0));
        let (r, g, b) = parse_hex_color("#ff8000");
        assert!((r - 1.0).abs() < 0.01 && (g - 0.502).abs() < 0.01 && b == 0.0);
        assert_eq!(parse_hex_color("#fff"), (1.0, 1.0, 1.0));
        assert_eq!(parse_hex_color("zzzz"), (0.0, 0.0, 0.0));
    }

    #[test]
    fn css_shadows_follow_63_shadowcss_rules() {
        // 1) 合法多层串：rgb() 里的逗号不能把层拆坏
        let b = block(json!({"type":"text","color":"#f57018","shadow":
            "rgb(255, 255, 255) -0.0399em -0.0289em 0em, rgb(255, 255, 255) -0.0346em -0.0373em 0em"}));
        let l = css_text_shadows(&b);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].rgb, (1.0, 1.0, 1.0));
        assert!((l[0].dx + 0.0399).abs() < 1e-6 && (l[0].dy + 0.0289).abs() < 1e-6);
        assert_eq!(l[0].blur, 0.0);
        assert_eq!(l[1].rgb, (1.0, 1.0, 1.0));
        assert!((l[1].dx + 0.0346).abs() < 1e-6);
        // 2) 混合 #hex + rgb 的四层串
        let b = block(json!({"type":"text","color":"#f57018","shadow":
            "rgb(255, 255, 255) -0.0298em 0.0215em 0em, #3D3B63 0.0268em 0em 0em"}));
        let l = css_text_shadows(&b);
        assert_eq!(l.len(), 2);
        assert!((l[1].rgb.0 - 61.0 / 255.0).abs() < 1e-4 && l[1].rgb.2 > 0.38 && l[1].rgb.2 < 0.40);
        // 3) "none"：亮字 → 6.3 兜底柔和黑影两层；深字 → 无阴影
        let light = block(json!({"type":"text","color":"#ffffff","shadow":"none"}));
        assert_eq!(css_text_shadows(&light).len(), 2, "亮字 none 应走兜底黑影");
        let dark = block(json!({"type":"text","color":"#013f40","shadow":"none"}));
        assert!(css_text_shadows(&dark).is_empty(), "深字 none 不给影子");
        // 4) 畸形串（px 开头）→ 深字按 6.3 兜底为无阴影
        let broken = block(json!({"type":"text","color":"#C01228","shadow":
            "px 0em 0.008em 0em, #FCF3F3 0em 0em 0.008em"}));
        assert!(css_text_shadows(&broken).is_empty());
        // 5) "false" → 无；布尔 shadow → 不在此解析（走旧硬阴影）
        let off = block(json!({"type":"text","color":"#ffffff","shadow":"false"}));
        assert!(css_text_shadows(&off).is_empty());
        let bool_sh = block(json!({"type":"text","color":"#ffffff","shadow":true}));
        assert!(css_text_shadows(&bool_sh).is_empty());
    }

    #[test]
    fn resolve_image_handles_abs_and_assets_relative() {
        let root = Path::new("C:/proj/assets");
        assert_eq!(
            resolve_image(Some(root), "pasted/a.png"),
            Some(PathBuf::from("C:/proj/assets/pasted/a.png"))
        );
        assert_eq!(
            resolve_image(Some(root), "assets/b.png"),
            Some(PathBuf::from("C:/proj/assets/b.png"))
        );
        assert_eq!(
            resolve_image(Some(root), "D:/x/c.png"),
            Some(PathBuf::from("D:/x/c.png"))
        );
        assert_eq!(resolve_image(None, "pasted/a.png"), None);
        assert_eq!(resolve_image(Some(root), ""), None);
    }

    #[test]
    fn renders_black_bg_and_white_text_pixels() {
        let fonts = FontRegistry::new().unwrap();
        let mut doc = base_doc();
        doc.lines = vec!["测试文字".into()];
        let bmp = render_bitmap(&fonts, &doc, 480, 270, None, VideoFrames::default()).unwrap();
        assert_eq!((bmp.w, bmp.h, bmp.data.len()), (480, 270, 480 * 270 * 4));
        // 左上角应为黑底
        let c = pix(&bmp, 2, 2);
        assert!(c[0] < 10 && c[1] < 10 && c[2] < 10);
        // 应有亮色文字像素（B/G/R 接近 255）
        let bright = bmp
            .data
            .chunks_exact(4)
            .any(|p| p[0] > 200 && p[1] > 200 && p[2] > 200);
        assert!(bright, "应画出亮色文字");
    }

    #[test]
    fn dim_mask_darkens_white_bg() {
        let fonts = FontRegistry::new().unwrap();
        let mut doc = base_doc();
        doc.bg_color = "#ffffff".into();
        let bmp = render_bitmap(&fonts, &doc, 64, 36, None, VideoFrames::default()).unwrap();
        let c = pix(&bmp, 1, 1);
        assert!(c[0] > 240 && c[1] > 240 && c[2] > 240);
        doc.dim = 1.0;
        let bmp2 = render_bitmap(&fonts, &doc, 64, 36, None, VideoFrames::default()).unwrap();
        let c2 = pix(&bmp2, 1, 1);
        assert!(
            c2[0] < 10 && c2[1] < 10 && c2[2] < 10,
            "dim=1 应压成黑：{:?}",
            c2
        );
    }

    #[test]
    fn bg_alpha_draws_red_backing_rect() {
        let fonts = FontRegistry::new().unwrap();
        let mut doc = base_doc();
        doc.lines = vec!["一排".into()];
        doc.style.bg_color = Some("#ff0000".into());
        doc.style.bg_alpha = Some(serde_json::Number::from(100));
        let bmp = render_bitmap(&fonts, &doc, 480, 270, None, VideoFrames::default()).unwrap();
        let red = bmp
            .data
            .chunks_exact(4)
            .any(|p| p[2] > 180 && p[0] < 60 && p[1] < 60);
        assert!(red, "bgAlpha>0 应画红底衬");
    }

    #[test]
    fn blocks_draw_text_and_shape() {
        let fonts = FontRegistry::new().unwrap();
        let mut doc = base_doc();
        doc.blocks = vec![
            block(json!({
                "type": "text", "text": "自由块", "x": 10, "y": 10, "w": 60, "h": 30,
                "fs": 10, "color": "#00ff00", "align": "center", "bold": true, "shadow": "false"
            })),
            block(json!({
                "type": "shape", "shape": "rect", "x": 70, "y": 70, "w": 20, "h": 20,
                "color": "#ff0000", "opacity": 1
            })),
        ];
        let bmp = render_bitmap(&fonts, &doc, 480, 270, None, VideoFrames::default()).unwrap();
        // 绿色文字像素
        let green = bmp
            .data
            .chunks_exact(4)
            .any(|p| p[1] > 180 && p[0] < 90 && p[2] < 90);
        assert!(green, "应画出绿色自由块文字");
        // 红色形状像素（中心 80%,80% → x=384, y=216）
        let c = pix(&bmp, 384, 216);
        assert!(c[2] > 200 && c[1] < 40 && c[0] < 40, "shape 红块：{:?}", c);
    }

    #[test]
    fn shape_63_fill_border_radius_render() {
        let fonts = FontRegistry::new().unwrap();
        let mut doc = base_doc();
        doc.blocks = vec![block(json!({
            "type": "shape", "shape": "rectangle", "x": 20, "y": 20, "w": 60, "h": 50,
            "radius": 0, "border": 40, "borderColor": "#FF0000", "borderA": 1,
            "fill": "#FFFFFF", "fillA": 0.69
        }))];
        let bmp = render_bitmap(&fonts, &doc, 320, 180, None, VideoFrames::default()).unwrap();
        // 中心：69% 白底（0.69*255≈176）
        let c = pix(&bmp, 160, 81);
        assert!(
            (c[0] as i32 - 176).abs() <= 4 && (c[2] as i32 - 176).abs() <= 4,
            "中心应 69% 白：{c:?}"
        );
        // 盒内左侧 40px@1920 的红色边框区域（x≈64..70.7）：红
        let e = pix(&bmp, 67, 81);
        assert!(e[2] > 200 && e[1] < 40 && e[0] < 40, "边框应红：{e:?}");
        // 盒外仍是黑
        let o = pix(&bmp, 58, 81);
        assert!(o[0] < 10 && o[1] < 10 && o[2] < 10, "盒外应黑：{o:?}");
    }

    #[test]
    fn overlay_image_is_skipped_when_missing_and_drawn_when_present() {
        let fonts = FontRegistry::new().unwrap();
        // 缺图不报错、整页仍渲染
        let mut doc = base_doc();
        doc.images = vec![block(json!({
            "src": "pasted/__no_such__.png", "x": 0, "y": 0, "w": 50, "h": 50
        }))];
        let bmp = render_bitmap(&fonts, &doc, 160, 90, None, VideoFrames::default()).unwrap();
        assert_eq!(pix(&bmp, 1, 1)[0], 0);

        // 项目 assets 里找一张真实样图（存在才跑图片像素断言）
        let assets = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let sample = assets.join("pasted/img_1797433919229_324.png");
        if sample.exists() {
            let mut doc = base_doc();
            doc.bg_color = "#0000ff".into(); // 蓝底：区分图块
            doc.images = vec![block(json!({
                "src": "pasted/img_1797433919229_324.png", "x": 0, "y": 0, "w": 100, "h": 100
            }))];
            let bmp = render_bitmap(
                &fonts,
                &doc,
                320,
                180,
                Some(&assets),
                VideoFrames::default(),
            )
            .unwrap();
            let non_blue = bmp
                .data
                .chunks_exact(4)
                .any(|p| !(p[0] > 230 && p[1] < 25 && p[2] > 230));
            assert!(non_blue, "叠加图片应画出像素");
        }
    }

    #[test]
    fn private_font_alias_is_actually_used_for_rendering() {
        let meta = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../content/fonts/builtin/_fonts_meta.json");
        if !meta.is_file() {
            eprintln!("skip: optional local builtin fonts not present in content/fonts/builtin");
            return;
        }
        let fonts = FontRegistry::new().unwrap();
        let mut yahei = base_doc();
        yahei.style.font = Some("Microsoft YaHei".into());
        yahei.lines = vec!["测试字体ABC".into()];
        let mut priv_font = base_doc();
        priv_font.style.font = Some("syhtnormal".into());
        priv_font.lines = yahei.lines.clone();
        let a = render_bitmap(&fonts, &yahei, 480, 270, None, VideoFrames::default()).unwrap();
        let b = render_bitmap(&fonts, &priv_font, 480, 270, None, VideoFrames::default()).unwrap();
        assert_ne!(
            a.data, b.data,
            "syhtnormal 应走私有字体，渲染结果应与雅黑不同"
        );
        let bright = b.data.chunks_exact(4).filter(|p| p[0] > 200).count();
        assert!(bright > 500, "私有字体渲染亮像素过少：{bright}");
    }

    #[test]
    fn fmt_mmss_formats_minutes_and_seconds() {
        assert_eq!(fmt_mmss(0), "00:00");
        assert_eq!(fmt_mmss(59), "00:59");
        assert_eq!(fmt_mmss(600), "10:00");
        assert_eq!(fmt_mmss(-5), "00:00");
    }

    #[test]
    fn countdown_draws_label_and_big_time() {
        let fonts = FontRegistry::new().unwrap();
        let mut doc = base_doc();
        doc.item_type = "countdown".into();
        doc.countdown_secs = Some(600);
        let bmp = render_bitmap(&fonts, &doc, 480, 270, None, VideoFrames::default()).unwrap();
        let bright = bmp.data.chunks_exact(4).filter(|p| p[0] > 180).count();
        assert!(bright > 300, "倒计时应有亮字：{bright}");
    }

    #[test]
    fn clock_and_timer_blocks_render() {
        let fonts = FontRegistry::new().unwrap();
        let now = 1_700_000_000_000i64;
        let mut doc = base_doc();
        doc.now_ms = now;
        doc.blocks = vec![
            block(json!({"type":"clock","x":10,"y":10,"w":80,"fs":8,"color":"#ffffff"})),
            block(
                json!({"type":"timer","x":10,"y":50,"w":80,"fs":8,"color":"#00ff00","timerSecs":125,"timerStart": now - 5000}),
            ),
        ];
        let bmp = render_bitmap(&fonts, &doc, 480, 270, None, VideoFrames::default()).unwrap();
        let white = bmp
            .data
            .chunks_exact(4)
            .filter(|p| p[0] > 180 && p[2] > 180)
            .count();
        let green = bmp
            .data
            .chunks_exact(4)
            .filter(|p| p[1] > 150 && p[0] < 90 && p[2] < 90)
            .count();
        assert!(white > 50, "clock 应画出白字：{white}");
        assert!(green > 50, "timer 应画出绿字：{green}");
    }

    #[test]
    fn notice_marquee_is_drawn_only_while_active() {
        use hc_model::NoticeState;
        let fonts = FontRegistry::new().unwrap();
        let mut doc = base_doc();
        let start = 1_700_000_000_000i64;
        doc.now_ms = start + 1000;
        doc.notice = Some(NoticeState {
            text: "请浙C·C12345车主挪车下! 通知测试".into(),
            until_ms: start + hc_model::notice::NOTICE_TTL_MS,
        });
        let bmp = render_bitmap(&fonts, &doc, 480, 270, None, VideoFrames::default()).unwrap();
        let bright_bottom = bmp
            .data
            .chunks_exact(4)
            .enumerate()
            .filter(|(i, p)| (*i as u32 / 480) >= 210 && p[0] > 180 && p[1] > 180 && p[2] > 180)
            .count();
        assert!(
            bright_bottom > 30,
            "跑马灯应出现在底栏（亮像素 {bright_bottom}）"
        );

        // 到期后消失
        doc.now_ms = start + hc_model::notice::NOTICE_TTL_MS;
        let bmp2 = render_bitmap(&fonts, &doc, 480, 270, None, VideoFrames::default()).unwrap();
        let bright_after = bmp2.data.chunks_exact(4).filter(|p| p[0] > 100).count();
        assert_eq!(bright_after, 0, "通知过期后不应绘制");
    }

    fn solid_frame(w: u32, h: u32, b: u8, g: u8, r: u8) -> BgraBitmap {
        let px = [b, g, r, 255];
        BgraBitmap {
            w,
            h,
            data: px
                .iter()
                .copied()
                .cycle()
                .take((w * h * 4) as usize)
                .collect(),
        }
    }

    #[test]
    fn video_frames_are_drawn_for_bg_and_item_slots() {
        let fonts = FontRegistry::new().unwrap();
        let red = solid_frame(8, 8, 0, 0, 255);
        let green = solid_frame(8, 8, 0, 255, 0);
        // 背景视频帧：铺满（cover），压暗为 0 时看到原色
        let doc = base_doc();
        let frames = VideoFrames {
            bg: Some(&red),
            item: None,
        };
        let bmp = render_bitmap(&fonts, &doc, 64, 36, None, frames).unwrap();
        let c = pix(&bmp, 32, 18);
        assert!(
            c[2] > 240 && c[1] < 10 && c[0] < 10,
            "背景帧应为红：{:?}",
            c
        );
        // 视频节目帧：is_video 时 contain 画在黑底上
        let mut vdoc = base_doc();
        vdoc.is_video = true;
        let frames = VideoFrames {
            bg: None,
            item: Some(&green),
        };
        let bmp = render_bitmap(&fonts, &vdoc, 64, 36, None, frames).unwrap();
        let c = pix(&bmp, 32, 18);
        assert!(
            c[1] > 240 && c[2] < 10 && c[0] < 10,
            "视频节目帧应为绿：{:?}",
            c
        );
        // 非视频节目不画 item 帧
        let bmp = render_bitmap(&fonts, &doc, 64, 36, None, frames).unwrap();
        assert!(pix(&bmp, 32, 18)[1] < 10);
    }

    #[test]
    fn video_bitmap_cache_reuses_and_updates_frames() {
        let fonts = FontRegistry::new().unwrap();
        let doc = base_doc();
        let red = solid_frame(8, 8, 0, 0, 255);
        let bmp = render_bitmap(
            &fonts,
            &doc,
            64,
            36,
            None,
            VideoFrames {
                bg: Some(&red),
                item: None,
            },
        )
        .unwrap();
        assert!(pix(&bmp, 32, 18)[2] > 240);
        // 同尺寸第二帧走 CopyFromMemory 复用路径：像素必须更新为绿
        let green = solid_frame(8, 8, 0, 255, 0);
        let bmp = render_bitmap(
            &fonts,
            &doc,
            64,
            36,
            None,
            VideoFrames {
                bg: Some(&green),
                item: None,
            },
        )
        .unwrap();
        let c = pix(&bmp, 32, 18);
        assert!(c[1] > 240 && c[2] < 10, "第二帧应覆盖旧位图：{:?}", c);
        // 尺寸变化：重建位图（16×8 红）
        let wide = solid_frame(16, 8, 0, 0, 255);
        let bmp = render_bitmap(
            &fonts,
            &doc,
            64,
            36,
            None,
            VideoFrames {
                bg: Some(&wide),
                item: None,
            },
        )
        .unwrap();
        assert!(pix(&bmp, 32, 18)[2] > 240);
        // 另一槽位（视频节目 item）不与 bg 串缓存：蓝帧走 item 槽位
        let blue = solid_frame(8, 8, 255, 0, 0);
        let mut vdoc = base_doc();
        vdoc.is_video = true;
        let bmp = render_bitmap(
            &fonts,
            &vdoc,
            64,
            36,
            None,
            VideoFrames {
                bg: None,
                item: Some(&blue),
            },
        )
        .unwrap();
        let c = pix(&bmp, 32, 18);
        assert!(c[0] > 240 && c[2] < 10, "item 槽位应画蓝帧：{:?}", c);
        // 同一个离屏目标上再画 bg 绿帧（槽位 0 缓存仍有效）
        let bmp = render_bitmap(
            &fonts,
            &doc,
            64,
            36,
            None,
            VideoFrames {
                bg: Some(&green),
                item: None,
            },
        )
        .unwrap();
        assert!(pix(&bmp, 32, 18)[1] > 240);
    }

    #[test]
    fn render_hwnd_rejects_invalid_handle() {
        let fonts = FontRegistry::new().unwrap();
        let doc = base_doc();
        let r = render_hwnd(&fonts, 0, &doc, 64, 36, None, VideoFrames::default());
        assert!(r.is_err());
    }

    #[test]
    fn p78_run_color_outline_and_block_hit() {
        let fonts = FontRegistry::new().unwrap();
        // ① 逐字颜色：前两字红、后两字继承块色白；无阴影无描边
        let mut doc = base_doc();
        doc.blocks = vec![block(json!({
            "type":"text","x":0,"y":0,"w":100,"fs":8,"color":"#ffffff","align":"left","lh":1.2,
            "bold":false,"shadow":"false","text":"红红白白",
            "runs":[{"text":"红红","color":"#ff0000"},{"text":"白白"}]
        }))];
        let bmp = render_bitmap(&fonts, &doc, 320, 180, None, VideoFrames::default()).unwrap();
        let mut red_pts = Vec::new();
        let mut white_pts = Vec::new();
        for y in 0..60u32 {
            for x in 0..240u32 {
                let c = pix(&bmp, x, y);
                // BGRA
                if c[2] > 150 && c[1] < 90 && c[0] < 90 {
                    red_pts.push(x);
                }
                if c[0] > 200 && c[1] > 200 && c[2] > 200 {
                    white_pts.push(x);
                }
            }
        }
        assert!(!red_pts.is_empty(), "应有红色逐字像素");
        assert!(!white_pts.is_empty(), "应有白色像素");
        let red_max = *red_pts.iter().max().unwrap();
        let white_min = *white_pts.iter().min().unwrap();
        assert!(
            red_max < white_min,
            "红字应在白字前面: red_max={red_max} white_min={white_min}"
        );
        assert!(red_max < 110, "红字应只占前两字宽: {red_max}");
        // ② 描边：整段绿色描边
        let mut doc2 = base_doc();
        doc2.blocks = vec![block(json!({
            "type":"text","x":0,"y":0,"w":100,"fs":8,"color":"#ffffff","align":"left","lh":1.2,
            "bold":false,"shadow":"false","text":"白白白白","outline":1.5,"outlineColor":"#00ff00"
        }))];
        let bmp2 = render_bitmap(&fonts, &doc2, 320, 180, None, VideoFrames::default()).unwrap();
        let mut green = 0;
        for y in 0..60u32 {
            for x in 0..240u32 {
                let c = pix(&bmp2, x, y);
                if c[1] > 150 && c[2] < 90 && c[0] < 90 {
                    green += 1;
                }
            }
        }
        assert!(green > 30, "应有绿色描边像素: {green}");

        // ③ 块命中 / 光标 / 选区矩形（StageRenderer 封装）
        let r = crate::StageRenderer::new().unwrap();
        let hit = r
            .block_hit(&doc, 0, 6.0, 15.0, 320.0, 180.0)
            .expect("应命中文字块");
        assert!(hit.utf16 < 4, "左上命中应靠前: {hit:?}");
        let hit_end = r
            .block_hit(&doc, 0, 140.0, 15.0, 320.0, 180.0)
            .expect("命中");
        assert!(hit_end.utf16 >= 2, "靠右命中应靠后: {hit_end:?}");
        let caret0 = r.block_caret(&doc, 0, 0, 320.0, 180.0).expect("caret");
        assert!(caret0[3] > 10.0, "光标高度应为一行高: {caret0:?}");
        let caret2 = r.block_caret(&doc, 0, 2, 320.0, 180.0).expect("caret2");
        assert!(
            caret2[0] > caret0[0] + 10.0,
            "第二个字的光标应更靠右: {caret0:?} {caret2:?}"
        );
        let rects = r.block_range_rects(&doc, 0, 0, 2, 320.0, 180.0);
        assert_eq!(rects.len(), 1, "前两字一行: {rects:?}");
        assert!(rects[0][2] > 20.0, "选区宽应≈两字: {rects:?}");
        // 非文字块（img）不参与文字命中
        let mut doc3 = base_doc();
        doc3.blocks = vec![block(
            json!({"type":"img","src":"x.png","x":0,"y":0,"w":50,"h":50}),
        )];
        assert!(r.block_hit(&doc3, 0, 10.0, 10.0, 320.0, 180.0).is_none());
        // utf16 ↔ 字符下标（含代理对）
        let s = "A😀中";
        assert_eq!(text::utf16_to_char(s, 0), 0);
        assert_eq!(text::utf16_to_char(s, 1), 1);
        assert_eq!(text::utf16_to_char(s, 3), 2);
        assert_eq!(text::utf16_to_char(s, 99), 3);
        assert_eq!(text::char_to_utf16(s, 2), 3);
        assert_eq!(text::char_to_utf16(s, 3), 4);
    }

    /// 2026-12-25（V1 2 报告 §6 D1/D2/D3）：验证
    /// ① render_bitmap_into 复用调用方缓冲（长度正确、两次输出逐字节一致）；
    /// ② TL_TARGET 按尺寸分槽（两种尺寸交替渲染不互相顶掉、最多 2 槽，超了淘汰最旧）；
    /// ③ draw_image 图片位图缓存（同一文件二次绘制不重复解码，缓存 1 条）。
    #[test]
    fn d1_d2_d3_render_into_slots_and_image_cache() {
        let fonts = FontRegistry::new().unwrap();
        let doc = base_doc();

        // ① D1：同一缓冲两次调用输出一致，长度固定
        let mut buf: Vec<u8> = Vec::new();
        render_bitmap_into(
            &fonts,
            &doc,
            320,
            180,
            None,
            VideoFrames::default(),
            DrawOpts::default(),
            &mut buf,
        )
        .unwrap();
        assert_eq!(buf.len(), 320 * 180 * 4);
        let first = buf.clone();
        buf.clear(); // 模拟复用（长度不足时应自行 resize）
        render_bitmap_into(
            &fonts,
            &doc,
            320,
            180,
            None,
            VideoFrames::default(),
            DrawOpts::default(),
            &mut buf,
        )
        .unwrap();
        assert_eq!(buf.len(), 320 * 180 * 4);
        assert_eq!(buf, first, "复用缓冲输出应与首次逐字节一致");

        // ② D2：两种尺寸各占一槽；再渲染第三种尺寸 → 仍 2 槽、淘汰最旧的 480×270
        let _ = render_bitmap(&fonts, &doc, 480, 270, None, VideoFrames::default()).unwrap();
        let _ = render_bitmap(&fonts, &doc, 320, 180, None, VideoFrames::default()).unwrap();
        TL_TARGET.with(|c| {
            let g = c.borrow();
            assert_eq!(g.len(), 2, "320×180 与 480×270 应各占一槽");
            assert_eq!((g[0].w, g[0].h), (320, 180), "最近使用的尺寸排最前");
        });
        let _ = render_bitmap(&fonts, &doc, 640, 360, None, VideoFrames::default()).unwrap();
        TL_TARGET.with(|c| {
            let g = c.borrow();
            assert_eq!(g.len(), 2, "超过上限应淘汰最旧槽");
            assert!(g.iter().any(|t| t.w == 640 && t.h == 360));
            assert!(
                !g.iter().any(|t| t.w == 480 && t.h == 270),
                "最旧尺寸应被淘汰"
            );
        });

        // ③ D3：写一张 1×1 透明 PNG，同线程连画两次 → 只解码一次、缓存 1 条
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let mut tmp = std::env::temp_dir();
        tmp.push(format!("hc_img_cache_test_{}.png", std::process::id()));
        std::fs::write(&tmp, PNG_1X1).unwrap();
        let (wic, _d2d) = factories().unwrap();
        let before = img_cache_len();
        let after = with_target(64, 36, |_bmp, rt| {
            draw_image(rt, &wic, &tmp, 0.0, 0.0, 64.0, 36.0, true)?;
            let n1 = img_cache_len();
            draw_image(rt, &wic, &tmp, 0.0, 0.0, 64.0, 36.0, true)?;
            let n2 = img_cache_len();
            Ok((n1, n2))
        })
        .unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(
            after,
            (before + 1, before + 1),
            "同一张图第二次应命中缓存不再加条目"
        );
    }

    #[test]
    fn img_decode_scales_to_box_and_caches_per_box() {
        // 2026-12-28 缩略图降本：200×100 的图画进 64×36 框，解码时应先缩到框够用的尺寸
        // （cover 取 max 比例 → 72×36），不再建 200×100 全尺寸位图；换框尺寸单独一条，画回原框命中。
        let _fonts = FontRegistry::new().unwrap(); // COM 初始化（与其它绘制测试一致）
        let (wic, _d2d) = factories().unwrap();
        let mut tmp = std::env::temp_dir();
        tmp.push(format!("hc_img_scale_test_{}.bmp", std::process::id()));
        write_bmp_24(&tmp, 200, 100);
        let res = with_target(64, 36, |_bmp, rt| {
            draw_image(rt, &wic, &tmp, 0.0, 0.0, 64.0, 36.0, true)?;
            let px_cover = img_cache_px_for(&tmp, (64, 36, 1));
            draw_image(rt, &wic, &tmp, 0.0, 0.0, 32.0, 18.0, true)?;
            let px_small = img_cache_px_for(&tmp, (32, 18, 1));
            let n_before = img_cache_len();
            draw_image(rt, &wic, &tmp, 0.0, 0.0, 64.0, 36.0, true)?;
            Ok((px_cover, px_small, n_before, img_cache_len()))
        })
        .unwrap();
        let _ = std::fs::remove_file(&tmp);
        let px_cover = res.0.expect("64×36 框应入缓存");
        let px_small = res.1.expect("32×18 框应单独入缓存");
        assert!(
            (64 * 36..=72 * 36).contains(&px_cover),
            "cover 64×36 框应缩到 72×36 以内，实得 {px_cover}px"
        );
        assert!(
            px_small <= 36 * 18,
            "32×18 框应缩到 36×18 以内，实得 {px_small}px"
        );
        assert!(px_small < px_cover);
        assert_eq!(res.3, res.2, "画回原框尺寸应命中缓存，不再加条目");
    }
}
