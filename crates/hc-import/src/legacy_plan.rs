//! 旧版 PC 工程（`{list:[{type,name,list:[{componentList,bgSrc,bgImg,verse,…}]}]}`）→ HC Plan v2。
//! 逐条移植自旧版 `tools/import_pc.js` 的 `convertPlan`（默认 faithful=true：诗歌/经文按页保版式、保原文）。

use serde_json::{json, Map, Value};
use std::path::Path;

fn strv(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}
fn num(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}
fn arr<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}
fn sorted_pages(v: &Value) -> Vec<&Value> {
    let mut a: Vec<&Value> = arr(v, "list").iter().collect();
    a.sort_by(|x, y| {
        let ox = num(x.get("order"));
        let oy = num(y.get("order"));
        (ox.is_none()).cmp(&oy.is_none()).then(
            ox.unwrap_or(0.0)
                .partial_cmp(&oy.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    a
}

fn collapse_ws(s: &str) -> String {
    s.split([' ', '\t', '\u{a0}', '\u{3000}'])
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
        .replace('\u{a0}', " ")
}

/// 去 HTML 标签；`<br>` / 块级闭合标签转换行，压空白、去空行。
pub fn html2text(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let b = s.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'<' {
            if let Some(rel) = s[i..].find('>') {
                let tag = s[i + 1..i + rel].trim().to_ascii_lowercase();
                let is_br = tag.starts_with("br");
                let is_block = [
                    "/div", "/p", "/li", "/tr", "/h1", "/h2", "/h3", "/h4", "/h5", "/h6",
                ]
                .iter()
                .any(|t| tag.starts_with(t));
                if is_br || is_block {
                    out.push('\n');
                }
                i += rel + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    let text = decode_entities(&out);
    text.split('\n')
        .map(collapse_ws)
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn ext_ok(p: &str) -> bool {
    let low = p.to_ascii_lowercase();
    [
        ".mp4", ".webm", ".mov", ".mkv", ".jpg", ".jpeg", ".png", ".webp", ".jfif", ".jpe", ".gif",
        ".bmp",
    ]
    .iter()
    .any(|e| low.ends_with(e))
}

/// 旧版 `normBg`：反斜杠→`/`、压重复 `/`、必须 `X:/` 且扩展名白名单且文件存在。
fn norm_bg(v: Option<&Value>) -> String {
    let raw = strv(v);
    if raw.is_empty() {
        return String::new();
    }
    let mut p = raw.replace('\\', "/");
    while p.contains("//") {
        p = p.replace("//", "/");
    }
    let bytes = p.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'/' {
        return String::new();
    }
    if !ext_ok(&p) || !Path::new(&p).is_file() {
        return String::new();
    }
    p
}

fn item_bg(it: &Value) -> String {
    for k in ["bgSrc", "bgImg"] {
        let f = norm_bg(it.get(k));
        if !f.is_empty() {
            return f;
        }
    }
    for pg in arr(it, "list") {
        for k in ["bgSrc", "bgImg"] {
            let f = norm_bg(pg.get(k));
            if !f.is_empty() {
                return f;
            }
        }
    }
    String::new()
}
fn item_bg_thumb(it: &Value) -> String {
    let own = norm_bg(it.get("bgImg"));
    if !own.is_empty() {
        return own;
    }
    for pg in arr(it, "list") {
        let img = norm_bg(pg.get("bgImg"));
        if !img.is_empty() {
            return img;
        }
    }
    String::new()
}
fn page_bg_pair(pg: &Value) -> (String, String) {
    let video = norm_bg(pg.get("bgSrc"));
    let image = norm_bg(pg.get("bgImg"));
    if !video.is_empty() {
        (
            video,
            if image.is_empty() {
                String::new()
            } else {
                image.clone()
            },
        )
    } else if !image.is_empty() {
        (image.clone(), image)
    } else {
        (String::new(), String::new())
    }
}
fn first_video_comp(pg: &Value) -> String {
    for c in arr(pg, "componentList") {
        if strv(c.get("type")) == "video" {
            let f = norm_bg(c.get("src"));
            if !f.is_empty() {
                return f;
            }
        }
    }
    String::new()
}
fn video_comp_thumb(pg: &Value, src: &str) -> String {
    if src.is_empty() {
        return String::new();
    }
    for c in arr(pg, "componentList") {
        if strv(c.get("type")) == "video" && norm_bg(c.get("src")) == src {
            let img = norm_bg(c.get("img"));
            if !img.is_empty() {
                return img;
            }
        }
    }
    String::new()
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn page_images_of(pg: &Value) -> Value {
    let mut out: Vec<(f64, Value)> = Vec::new();
    for c in arr(pg, "componentList") {
        if strv(c.get("type")) != "image" {
            continue;
        }
        let src = norm_bg(c.get("src"));
        if src.is_empty() {
            continue;
        }
        let st = c.get("style").unwrap_or(&Value::Null);
        let (Some(x), Some(y), Some(w), Some(h)) = (
            num(st.get("left")),
            num(st.get("top")),
            num(st.get("width")),
            num(st.get("height")),
        ) else {
            continue;
        };
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let z = num(c.get("zIndex")).unwrap_or(0.0);
        out.push((
            z,
            json!({"src": src, "x": r2(x / 19.2), "y": r2(y / 10.8), "w": r2(w / 19.2), "h": r2(h / 10.8),
                   "rotate": r2(num(st.get("rotate")).unwrap_or(0.0)), "z": z}),
        ));
    }
    out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Value::Array(out.into_iter().map(|(_, v)| v).collect())
}

fn html_font_color(s: &str) -> String {
    let low = s.to_ascii_lowercase();
    if let Some(i) = low.find("<font") {
        let rest = &s[i..];
        let rlow = rest.to_ascii_lowercase();
        if let Some(ci) = rlow.find("color=") {
            let after = rest[ci + 6..].trim_start();
            let q = after.chars().next().unwrap_or(' ');
            if q == '"' || q == '\'' {
                if let Some(end) = after[1..].find(q) {
                    return after[1..1 + end].to_string();
                }
            }
        }
    }
    if let Some(ci) = low.find("color") {
        let rest = s[ci + 5..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let end = rest.find([';', '"', '\'']).unwrap_or(rest.len());
            return rest[..end].trim().to_string();
        }
    }
    String::new()
}

fn css_last_value(s: &str, prop: &str) -> Option<String> {
    let low = s.to_ascii_lowercase();
    let mut last: Option<String> = None;
    let mut from = 0usize;
    while let Some(rel) = low[from..].find(prop) {
        let at = from + rel + prop.len();
        let rest = s[at..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let end = rest.find([';', '&', '"', '\'', '}']).unwrap_or(rest.len());
            last = Some(rest[..end].trim().to_string());
        }
        from = at;
    }
    last
}

fn html_font_weight(s: &str) -> Option<bool> {
    let last = css_last_value(s, "font-weight")?.to_ascii_lowercase();
    if last.contains("normal") || last.contains("400") || last.contains("lighter") {
        Some(false)
    } else if last.contains("bold")
        || ["500", "600", "700", "800", "900"]
            .iter()
            .any(|x| last.contains(x))
    {
        Some(true)
    } else {
        None
    }
}

fn html_font_size(s: &str, fallback: f64) -> f64 {
    let low = s.to_ascii_lowercase();
    let mut last: Option<f64> = None;
    let mut from = 0usize;
    while let Some(rel) = low[from..].find("font-size") {
        let at = from + rel + "font-size".len();
        let rest = low[at..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let rest = rest.trim_start();
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(rest.len());
            if end > 0 {
                let after = rest[end..].trim_start();
                if after.starts_with("px") {
                    if let Ok(n) = rest[..end].parse::<f64>() {
                        if n > 0.0 {
                            last = Some(n);
                        }
                    }
                }
            }
        }
        from = at;
    }
    last.unwrap_or(fallback)
}

fn px2em(v: f64, fs_px: f64) -> String {
    let n = if fs_px > 0.0 { v / fs_px } else { 0.0 };
    let r = (n * 10000.0).round() / 10000.0;
    if (r - r.round()).abs() < 1e-9 {
        format!("{}", r.round() as i64)
    } else {
        format!("{r}")
    }
}

fn is_shadow_color(tok: &str) -> bool {
    let t = tok.trim();
    if t.is_empty() {
        return false;
    }
    let low = t.to_ascii_lowercase();
    if ["text-shadow", "font", "font-size", "line-height", "color"].contains(&low.as_str()) {
        return false;
    }
    if low.starts_with("rgb(") || low.starts_with("rgba(") || low.starts_with('#') {
        return true;
    }
    t.chars().all(|c| c.is_ascii_alphabetic())
}

/// 简化版旧版 text-shadow：合并 `style.fontStroke` 与最后一段 `text-shadow`，提取 颜色+px 三元组，换算 em。
fn text_shadow_of(c: &Value) -> String {
    let st = c.get("style").unwrap_or(&Value::Null);
    let text = strv(c.get("text"));
    let low = text.to_ascii_lowercase();
    let mut last_shadow = String::new();
    let mut from = 0usize;
    while let Some(rel) = low[from..].find("text-shadow") {
        let at = from + rel + "text-shadow".len();
        let rest = text[at..].trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            let end = rest.find([';', '"']).unwrap_or(rest.len());
            last_shadow = rest[..end].trim().to_string();
        }
        from = at;
    }
    let raw = format!("{};{}", strv(st.get("fontStroke")), last_shadow);
    let fs_px = html_font_size(&text, num(st.get("fontSize")).unwrap_or(74.0));
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut push = |color: &str, x: f64, y: f64, blur: f64| {
        if x == 0.0 && y == 0.0 && blur == 0.0 {
            return;
        }
        let key = format!("{color}|{x}|{y}|{blur}");
        if seen.contains(&key) {
            return;
        }
        seen.push(key);
        out.push(format!(
            "{color} {}em {}em {}em",
            px2em(x, fs_px),
            px2em(y, fs_px),
            px2em(blur, fs_px)
        ));
    };
    for part in raw.split([',', ';']) {
        // rgb(...) 里本身有逗号，先按空白 token 更稳：把逗号分隔的多阴影还原成空格 token
        let cleaned = part.trim();
        if cleaned.is_empty() {
            continue;
        }
        let toks: Vec<&str> = cleaned.split_whitespace().collect();
        let mut color: Option<&str> = None;
        let mut nums: Vec<f64> = Vec::new();
        for t in toks {
            if let Some(v) = t.strip_suffix("px").and_then(|x| x.parse::<f64>().ok()) {
                nums.push(v);
            } else if is_shadow_color(t) && color.is_none() {
                color = Some(t);
            }
        }
        if let Some(col) = color {
            if nums.len() >= 2 {
                push(col, nums[0], nums[1], *nums.get(2).unwrap_or(&0.0));
            }
        }
    }
    // 额外按 split(',') 处理 rgb(...) 的拆分场景（逐个逗号片段重新聚合同一阴影）
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for part in raw.split(',') {
        let p = part.trim();
        if p.contains("rgb") && p.contains('(') && !p.contains(')') {
            cur.push_str(p);
        } else if !cur.is_empty() {
            cur.push(',');
            cur.push_str(p);
            if cur.contains(')') {
                chunks.push(std::mem::take(&mut cur));
            }
        } else {
            chunks.push(p.to_string());
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    for chunk in chunks {
        let toks: Vec<&str> = chunk.split_whitespace().collect();
        let mut color: Option<String> = None;
        let mut nums: Vec<f64> = Vec::new();
        for t in toks {
            if let Some(v) = t.strip_suffix("px").and_then(|x| x.parse::<f64>().ok()) {
                nums.push(v);
            } else if color.is_none() && is_shadow_color(t) {
                color = Some(t.to_string());
            }
        }
        if let (Some(col), true) = (color, nums.len() >= 2) {
            push(&col, nums[0], nums[1], *nums.get(2).unwrap_or(&0.0));
        }
    }
    out.truncate(8);
    out.join(", ")
}

fn comp_text(c: &Value) -> String {
    let t = {
        let a = strv(c.get("text"));
        if a.is_empty() {
            strv(c.get("verse"))
        } else {
            a
        }
    };
    html2text(&t)
}

fn text_block_of(c: &Value, keep_empty: bool) -> Option<Value> {
    let text = comp_text(c);
    if text.is_empty() && !keep_empty {
        return None;
    }
    let st = c.get("style").unwrap_or(&Value::Null);
    let left = num(st.get("left"));
    let top = num(st.get("top"));
    let width = num(st.get("width"));
    let height = num(st.get("height"));
    let x = left.map(|v| v / 19.2).unwrap_or(4.0).min(1000.0);
    let y = top.map(|v| v / 10.8).unwrap_or(70.0).min(1000.0);
    let w = width.filter(|v| *v > 0.0).map(|v| v / 19.2).unwrap_or(92.0);
    let h = height.filter(|v| *v > 0.0).map(|v| v / 10.8).unwrap_or(0.0);
    let fs = html_font_size(&text, num(st.get("fontSize")).unwrap_or(74.0)) / 19.2;
    let font_raw = strv(st.get("fontFamily"));
    let font = font_raw
        .split(',')
        .next()
        .unwrap_or("Microsoft YaHei")
        .replace(['\\', '\'', '"'], "")
        .trim()
        .to_string();
    let font = if font.is_empty() {
        "Microsoft YaHei".to_string()
    } else {
        font
    };
    let font = if font == "yshbt" {
        "syhtnormal".to_string()
    } else {
        font
    };
    let bold = html_font_weight(&text).unwrap_or_else(|| {
        matches!(
            strv(st.get("fontBold")).to_ascii_lowercase().as_str(),
            "bold" | "700" | "800" | "900"
        )
    });
    let shadow = text_shadow_of(c);
    let color = {
        let c1 = html_font_color(&text);
        if c1.is_empty() {
            strv(st.get("fontColor"))
        } else {
            c1
        }
    };
    let color = if color.is_empty() {
        "#ffffff".to_string()
    } else {
        color
    };
    let align = {
        let a = strv(st.get("textAlign"));
        if a.is_empty() {
            "center".to_string()
        } else {
            a
        }
    };
    let lh = num(st.get("lineHeight")).unwrap_or(1.2);
    Some(json!({
        "type": "text", "text": text,
        "x": r2(x), "y": r2(y), "w": r2(w), "h": r2(h), "fs": r2(fs),
        "color": color, "align": align, "valign": strv(st.get("verticalAlign")),
        "lh": r2(lh), "bold": bold, "font": font,
        "shadow": if shadow.is_empty() { "none".to_string() } else { shadow },
        "rotate": r2(num(st.get("rotate")).unwrap_or(0.0)), "z": num(c.get("zIndex")).unwrap_or(0.0)
    }))
}

fn image_block_of(c: &Value) -> Option<Value> {
    let src = norm_bg(c.get("src"));
    if src.is_empty() {
        return None;
    }
    let st = c.get("style").unwrap_or(&Value::Null);
    let (Some(l), Some(t), Some(w), Some(h)) = (
        num(st.get("left")),
        num(st.get("top")),
        num(st.get("width")),
        num(st.get("height")),
    ) else {
        return None;
    };
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    Some(
        json!({"type":"img","src":src,"x":r2(l/19.2),"y":r2(t/10.8),"w":r2(w/19.2),"h":r2(h/10.8),
        "rotate": r2(num(st.get("rotate")).unwrap_or(0.0)), "z": num(c.get("zIndex")).unwrap_or(0.0)}),
    )
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}
fn shape_block_of(c: &Value) -> Option<Value> {
    let st = c.get("style").unwrap_or(&Value::Null);
    let (Some(l), Some(t), Some(w), Some(h)) = (
        num(st.get("left")),
        num(st.get("top")),
        num(st.get("width")),
        num(st.get("height")),
    ) else {
        return None;
    };
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let border_a = match st.get("borderTransparency") {
        None | Some(Value::Null) => 1.0,
        Some(v) => clamp01(num(Some(v)).unwrap_or(0.0)),
    };
    let fill_a = match st.get("backgroundColorTransparency") {
        None | Some(Value::Null) => 1.0,
        Some(v) => clamp01(num(Some(v)).unwrap_or(0.0)),
    };
    Some(json!({
        "type":"shape","shape":strv(c.get("type")),"x":r2(l/19.2),"y":r2(t/10.8),"w":r2(w/19.2),"h":r2(h/10.8),
        "rotate": r2(num(st.get("rotate")).unwrap_or(0.0)), "z": num(c.get("zIndex")).unwrap_or(0.0),
        "radius": num(st.get("borderRadius")).unwrap_or(0.0),
        "border": num(st.get("border")).unwrap_or(0.0),
        "borderColor": strv(st.get("borderColor")), "borderA": border_a,
        "fill": strv(st.get("backgroundColor")), "fillA": fill_a
    }))
}

fn page_verse_text(pg: &Value) -> String {
    let v = strv(pg.get("verse"));
    if v.trim().is_empty() {
        return String::new();
    }
    v.replace("\\n", "\n")
        .split('\n')
        .map(collapse_ws)
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn page_text_blocks_of(pg: &Value, use_verse: bool) -> Vec<Value> {
    let mut out: Vec<(f64, Value)> = Vec::new();
    for c in arr(pg, "componentList") {
        let ty = strv(c.get("type"));
        let b = if ty == "text" {
            text_block_of(c, use_verse)
        } else if ty == "image" {
            image_block_of(c)
        } else if ty == "rectangle" || ty == "round" {
            shape_block_of(c)
        } else if ty == "time" {
            text_block_of(c, false)
        } else {
            None
        };
        if let Some(v) = b {
            let z = num(v.get("z")).unwrap_or(0.0);
            out.push((z, v));
        }
    }
    out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut blocks: Vec<Value> = out.into_iter().map(|(_, v)| v).collect();
    if use_verse {
        let vt = page_verse_text(pg);
        if !vt.is_empty() {
            let mut best: Option<(f64, usize)> = None;
            for (i, b) in blocks.iter().enumerate() {
                if strv(b.get("type")) != "text" {
                    continue;
                }
                let w = num(b.get("w")).unwrap_or(0.0);
                let h = num(b.get("h")).unwrap_or(0.0).max(1.0);
                let a = w * h;
                if best.map(|(ba, _)| a > ba).unwrap_or(true) {
                    best = Some((a, i));
                }
            }
            if let Some((_, i)) = best {
                if let Some(o) = blocks[i].as_object_mut() {
                    o.insert("text".into(), Value::String(vt));
                }
            }
        }
    }
    blocks
}

fn page_text(pg: &Value) -> String {
    let mut xs: Vec<(f64, String)> = arr(pg, "componentList")
        .iter()
        .filter(|c| strv(c.get("type")) == "text")
        .map(|c| (num(c.get("zIndex")).unwrap_or(0.0), comp_text(c)))
        .collect();
    xs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    xs.into_iter()
        .map(|(_, t)| t)
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn page_text_color(pg: &Value) -> String {
    let mut xs: Vec<(usize, String)> = arr(pg, "componentList")
        .iter()
        .filter(|c| strv(c.get("type")) == "text")
        .filter_map(|c| {
            let t = comp_text(c);
            (!t.is_empty()).then(|| (t.chars().count(), html_font_color(&strv(c.get("text")))))
        })
        .collect();
    xs.sort_by_key(|a| std::cmp::Reverse(a.0));
    xs.first().map(|x| x.1.clone()).unwrap_or_default()
}

fn lyric_of_page(pg: &Value) -> Vec<String> {
    let v = strv(pg.get("verse"));
    if !v.trim().is_empty() {
        let lines: Vec<String> = v
            .replace("\\n", "\n")
            .split('\n')
            .map(collapse_ws)
            .filter(|x| !x.is_empty())
            .collect();
        if !lines.is_empty() {
            return lines;
        }
    }
    page_text(pg)
        .split('\n')
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

fn page_bg_color(pg: &Value) -> String {
    strv(pg.get("bgColor")).trim().to_string()
}

fn bible_verses(it: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let refname = strv(it.get("name"));
    for pg in sorted_pages(it) {
        let mut xs: Vec<&Value> = arr(pg, "componentList")
            .iter()
            .filter(|c| strv(c.get("type")) == "text")
            .collect();
        xs.sort_by(|a, b| {
            num(a.get("zIndex"))
                .unwrap_or(0.0)
                .partial_cmp(&num(b.get("zIndex")).unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut text = String::new();
        let mut vno: Option<i64> = None;
        for c in xs {
            let raw = strv(c.get("text"));
            if let Some(pos) = raw.find("class=\"verseId\"") {
                let rest = &raw[pos + "class=\"verseId\"".len()..];
                let after_gt = rest.find('>').map(|i| &rest[i + 1..]).unwrap_or("");
                let digits: String = after_gt
                    .trim_start()
                    .chars()
                    .take_while(|ch| ch.is_ascii_digit())
                    .collect();
                if let Ok(n) = digits.parse::<i64>() {
                    vno = Some(n);
                }
            }
            if num(c.get("textCategory")).map(|v| v as i64) == Some(4) {
                continue;
            }
            let t = comp_text(c);
            if t.is_empty() {
                continue;
            }
            // 跳过 “中文 章:节” 标题行
            let first_word: String = t
                .trim_start()
                .chars()
                .take_while(|ch| ('\u{4e00}'..='\u{9fa5}').contains(ch))
                .collect();
            if !first_word.is_empty() {
                let rest = t.trim_start()[first_word.len()..].trim_start();
                if rest
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false)
                    && rest.contains(':')
                {
                    continue;
                }
            }
            if text.is_empty() {
                text = t;
            }
        }
        if text.is_empty() {
            continue;
        }
        if vno.is_none() {
            let trimmed = text.trim_start();
            let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() && trimmed[digits.len()..].starts_with(char::is_whitespace) {
                if let Ok(n) = digits.parse::<i64>() {
                    vno = Some(n);
                    text = trimmed[digits.len()..].trim_start().to_string();
                }
            }
        }
        if vno.is_none() {
            let mut found_ref = None;
            if let Some(ci) = refname.find(':') {
                let before: String = refname[..ci]
                    .chars()
                    .rev()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                let ch: String = refname[ci + 1..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let (Ok(_), Ok(v)) = (
                    before.chars().rev().collect::<String>().parse::<i64>(),
                    ch.parse::<i64>(),
                ) {
                    found_ref = Some(v + out.len() as i64);
                }
            }
            vno = Some(found_ref.unwrap_or(out.len() as i64 + 1));
        }
        let vno = vno.unwrap_or(1);
        let prefix = format!("{vno} ");
        let text = text
            .trim_start()
            .strip_prefix(&prefix)
            .unwrap_or(text.trim_start())
            .trim()
            .to_string();
        out.push(json!({"v": vno, "t": text, "no": out.len() + 1}));
    }
    for (i, v) in out.iter_mut().enumerate() {
        if let Some(o) = v.as_object_mut() {
            o.insert("no".into(), json!(i + 1));
        }
    }
    out
}

fn def_style() -> Value {
    json!({
        "scale": 1, "color": "#ffffff", "shadow": 85, "bgColor": "#000000", "bgAlpha": 0,
        "font": "Microsoft YaHei", "posY": 12, "posX": 0, "align": "center",
        "lineHeight": 1.36, "dim": 18, "titleOn": true
    })
}
fn dim0_style() -> Value {
    let mut s = def_style();
    if let Some(o) = s.as_object_mut() {
        o.insert("dim".into(), json!(0));
    }
    s
}

fn base_item(it: &Value, nm: &str, bg: &str, bg_thumb: &str, bg_color: &str) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("name".into(), json!(nm));
    m.insert("bg".into(), json!(bg));
    m.insert("bgThumb".into(), json!(bg_thumb));
    m.insert("bgColor".into(), json!(bg_color));
    // 导入自带的背景是节目原有背景，不是用户后来自选的「自定义背景」：
    // 不能标 bgCustom=true，否则套模板时模板背景会被挡住（6.3 applyTplToItem 只在 !bgCustom 时换背景）。
    m.insert("bgCustom".into(), json!(false));
    m.insert("style".into(), dim0_style());
    m.insert("titleStyle".into(), dim0_style());
    m.insert("tpl".into(), json!(""));
    // 旧版 type 只为后面分支使用，不写回新项（新项 type 由分支决定）
    let _ = it;
    m
}

#[allow(clippy::too_many_arguments)]
fn generic_text_item(
    it: &Value,
    pages: &[&Value],
    base: &Map<String, Value>,
    nm: &str,
) -> Option<Value> {
    let mut lines: Vec<String> = Vec::new();
    let mut page_bgs: Vec<String> = Vec::new();
    let mut page_bg_thumbs: Vec<String> = Vec::new();
    let mut page_images: Vec<Value> = Vec::new();
    let mut page_colors: Vec<String> = Vec::new();
    let mut page_text_blocks: Vec<Value> = Vec::new();
    let mut page_bg_colors: Vec<String> = Vec::new();
    let item_main = item_bg(it);
    let item_thumb = {
        let t = item_bg_thumb(it);
        if t.is_empty() {
            item_main.clone()
        } else {
            t
        }
    };
    let ty = num(it.get("type")).unwrap_or(0.0) as i64;
    for pg in pages {
        let (mut main, mut thumb) = page_bg_pair(pg);
        if main.is_empty() {
            main = first_video_comp(pg);
            thumb = video_comp_thumb(pg, &main);
        }
        if main.is_empty() && !item_main.is_empty() {
            main = item_main.clone();
            thumb = item_thumb.clone();
        }
        let txt = if ty == 1 || ty == 2 {
            let l = lyric_of_page(pg).join("\n");
            if !l.is_empty() {
                l
            } else {
                page_text(pg)
            }
        } else {
            page_text(pg)
        };
        lines.push(txt);
        page_bgs.push(main.clone());
        page_bg_thumbs.push(if thumb.is_empty() { main } else { thumb });
        page_bg_colors.push(page_bg_color(pg));
        page_images.push(page_images_of(pg));
        page_colors.push(page_text_color(pg));
        page_text_blocks.push(Value::Array(page_text_blocks_of(pg, ty == 1 || ty == 2)));
    }
    if lines.is_empty() {
        return None;
    }
    let bg_color = {
        let b = strv(base.get("bgColor"));
        if !b.is_empty() {
            b
        } else {
            page_bg_colors
                .iter()
                .find(|x| !x.is_empty())
                .cloned()
                .unwrap_or_default()
        }
    };
    let bg = {
        let b = item_bg(it);
        if !b.is_empty() {
            b
        } else {
            page_bgs
                .iter()
                .find(|x| !x.is_empty())
                .cloned()
                .unwrap_or_default()
        }
    };
    let mut o = base.clone();
    o.insert("type".into(), json!("text"));
    o.insert("name".into(), json!(nm));
    o.insert("lines".into(), json!(lines));
    o.insert("pageBgs".into(), json!(page_bgs));
    o.insert("pageBgThumbs".into(), json!(page_bg_thumbs));
    o.insert("pageBgColors".into(), json!(page_bg_colors));
    o.insert("pageImages".into(), json!(page_images));
    o.insert("pageColors".into(), json!(page_colors));
    o.insert("pageTextBlocks".into(), json!(page_text_blocks));
    o.insert("bgColor".into(), json!(bg_color));
    o.insert("bg".into(), json!(bg));
    o.insert("from".into(), json!("legacy"));
    Some(Value::Object(o))
}

fn poem_sections_of(it: &Value) -> Vec<Value> {
    let mut secs: Vec<Value> = Vec::new();
    for pg in sorted_pages(it) {
        if pg
            .get("isSongName")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        let lines = lyric_of_page(pg);
        if lines.is_empty() {
            continue;
        }
        secs.push(json!({"label": "", "no": secs.len() + 1, "lines": lines}));
    }
    secs
}

/// 旧版节目单对象（`{list:[…]}`）→ 新 Plan v2。
pub fn convert_legacy_plan(j: &Value) -> Result<Value, String> {
    let mut items: Vec<Value> = Vec::new();
    let src = sorted_pages(j);
    for it in src {
        let nm0 = strv(it.get("name")).trim().to_string();
        let nm = if nm0.is_empty() {
            "未命名".to_string()
        } else {
            nm0
        };
        let bg = item_bg(it);
        let bg_thumb = item_bg_thumb(it);
        let bg_color = strv(it.get("bgColor")).trim().to_string();
        let pages = sorted_pages(it);
        let base = base_item(it, &nm, &bg, &bg_thumb, &bg_color);
        let ty = num(it.get("type")).unwrap_or(0.0) as i64;
        if ty == 1 || ty == 2 {
            let Some(mut item) = generic_text_item(it, &pages, &base, &nm) else {
                continue;
            };
            if let Some(o) = item.as_object_mut() {
                if ty == 1 {
                    o.insert("poemSections".into(), json!(poem_sections_of(it)));
                } else {
                    o.insert("verses".into(), json!(bible_verses(it)));
                    o.insert("ref".into(), json!(nm));
                    o.insert("version".into(), json!("CUVS"));
                }
            }
            items.push(item);
            continue;
        }
        if ty == 3 {
            let mut lines: Vec<String> = Vec::new();
            let mut page_bgs: Vec<String> = Vec::new();
            let mut page_bg_thumbs: Vec<String> = Vec::new();
            let mut page_bg_colors: Vec<String> = Vec::new();
            let mut first = String::new();
            for pg in &pages {
                let mut s = page_bg_pair(pg).0;
                if s.is_empty() {
                    s = first_video_comp(pg);
                }
                if s.is_empty() {
                    for c in arr(pg, "componentList") {
                        let f = norm_bg(c.get("src"));
                        if !f.is_empty() {
                            s = f;
                            break;
                        }
                    }
                }
                let txt = page_text(pg);
                lines.push(txt);
                page_bgs.push(s.clone());
                let th = page_bg_pair(pg).1;
                let th = if !th.is_empty() {
                    th
                } else {
                    video_comp_thumb(pg, &s)
                };
                page_bg_thumbs.push(if !th.is_empty() { th } else { s.clone() });
                page_bg_colors.push(page_bg_color(pg));
                if first.is_empty() && !s.is_empty() {
                    first = s;
                }
            }
            if lines.is_empty() {
                continue;
            }
            let only_src = if page_bgs.len() == 1 {
                page_bgs[0].clone()
            } else {
                String::new()
            };
            let only_text_empty = lines.iter().all(|x| x.trim().is_empty());
            let low = only_src.to_ascii_lowercase();
            if pages.len() == 1
                && only_text_empty
                && [".mp4", ".webm", ".mov", ".m4v", ".mkv"]
                    .iter()
                    .any(|e| low.ends_with(e))
            {
                let mut o = base.clone();
                o.insert("type".into(), json!("video"));
                o.insert("src".into(), json!(only_src));
                let vt = video_comp_thumb(pages[0], &only_src);
                let bt = if vt.is_empty() {
                    strv(base.get("bgThumb"))
                } else {
                    vt
                };
                o.insert("bgThumb".into(), json!(bt));
                o.insert("from".into(), json!("legacy"));
                items.push(Value::Object(o));
                continue;
            }
            if pages.len() == 1
                && only_text_empty
                && [".mp3", ".wav", ".m4a", ".aac", ".ogg"]
                    .iter()
                    .any(|e| low.ends_with(e))
            {
                let mut o = base.clone();
                o.insert("type".into(), json!("audio"));
                o.insert("src".into(), json!(only_src));
                o.insert("volume".into(), json!(80));
                o.insert("loop".into(), json!(false));
                o.insert("from".into(), json!("legacy"));
                items.push(Value::Object(o));
                continue;
            }
            let mut o = base.clone();
            let final_bg = if !first.is_empty() { first } else { bg.clone() };
            let final_color = {
                let b = strv(base.get("bgColor"));
                if !b.is_empty() {
                    b
                } else {
                    page_bg_colors
                        .iter()
                        .find(|x| !x.is_empty())
                        .cloned()
                        .unwrap_or_default()
                }
            };
            let mut ts = base.get("titleStyle").cloned().unwrap_or_else(def_style);
            if let Some(ts_o) = ts.as_object_mut() {
                ts_o.insert("titleOn".into(), json!(false));
            }
            o.insert("type".into(), json!("text"));
            o.insert("name".into(), json!(nm));
            o.insert("bg".into(), json!(final_bg));
            o.insert("bgColor".into(), json!(final_color));
            o.insert("lines".into(), json!(lines));
            o.insert("pageBgs".into(), json!(page_bgs));
            o.insert("pageBgThumbs".into(), json!(page_bg_thumbs));
            o.insert("pageBgColors".into(), json!(page_bg_colors));
            o.insert("titleStyle".into(), ts);
            o.insert("from".into(), json!("legacy"));
            items.push(Value::Object(o));
            continue;
        }
        // type 0 / 其他：自由排版文本项
        if let Some(item) = generic_text_item(it, &pages, &base, &nm) {
            items.push(item);
        }
    }
    let name = strv(j.get("name"));
    let updated = j.get("updatedTime").cloned().unwrap_or(Value::Null);
    Ok(json!({
        "version": 2,
        "name": name,
        "updated": updated,
        "items": items,
        "from": "legacy"
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html2text_and_legacy_plan_faithful() {
        assert_eq!(
            html2text("<div>第一行<br>第二&nbsp;行</div><p>  A  B </p>"),
            "第一行\n第二 行\nA B"
        );
        assert_eq!(
            html_font_weight("font-weight:bold;font-weight:normal"),
            Some(false)
        );
        assert_eq!(
            html_font_size("font-size:100px;font-size:200px", 74.0),
            200.0
        );
        let old = json!({
            "name": "测试场",
            "updatedTime": "2026-01-01",
            "list": [{
                "order": 1, "type": 2, "name": "约翰福音 3:16",
                "bgColor": "#112233",
                "list": [{
                    "order": 1,
                    "verse": "神爱世人\\n甚至将他的独生子赐给他们",
                    "componentList": [
                        {"type": "text", "zIndex": 1, "style": {"left": 0, "top": 0, "width": 1920, "height": 1080, "fontSize": 100},
                         "text": "<font style=\"font-size:200px;color:#ff0000\">示例</font>"},
                        {"type": "rectangle", "zIndex": 0, "style": {"left": 0, "top": 0, "width": 192.0, "height": 108.0}}
                    ]
                }]
            }]
        });
        let p = convert_legacy_plan(&old).unwrap();
        assert_eq!(p["items"].as_array().unwrap().len(), 1);
        let it = &p["items"][0];
        assert_eq!(it["type"], "text");
        assert_eq!(it["from"], "legacy");
        assert_eq!(it["lines"][0], "神爱世人\n甚至将他的独生子赐给他们");
        assert_eq!(it["verses"][0]["v"], 16);
        assert_eq!(it["style"]["dim"], 0);
        let blk = &it["pageTextBlocks"][0].as_array().unwrap();
        assert_eq!(
            blk.iter().find(|b| b["type"] == "text").unwrap()["text"],
            "神爱世人\n甚至将他的独生子赐给他们"
        );
    }

    #[test]
    fn jfif_image_component_is_kept() {
        // 6.3 导出的 .pect 里图片常见 .jfif（JPEG 的另一种扩展名）：导入不能当未知扩展名丢掉（否则整页空白）。
        assert!(ext_ok("D:/x/a.JFIF"));
        assert!(ext_ok("D:/x/a.jpe"));
        let dir = std::env::temp_dir().join(format!("hc-jfif-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("1798128693803.jfif");
        std::fs::write(&f, b"jfif-placeholder").unwrap();
        let src = f.to_string_lossy().replace('\\', "/");
        let old = json!({
            "name": "双簧场",
            "list": [{
                "order": 1, "type": 0, "name": "双簧", "bgColor": "#ffffff",
                "list": [{
                    "order": 0, "content": "",
                    "componentList": [{
                        "type": "image", "zIndex": 1,
                        "style": {"left": 0, "top": 0, "width": 1920, "height": 1080},
                        "src": src
                    }]
                }]
            }]
        });
        let p = convert_legacy_plan(&old).unwrap();
        let it = &p["items"][0];
        let imgs = it["pageImages"][0].as_array().unwrap();
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0]["src"], src);
        assert_eq!(imgs[0]["w"], 100.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
