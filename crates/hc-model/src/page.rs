//! 页面推导：`V2Page` / `build_pages` / `page_content`（docs/03 §1.2 `page`）。

use crate::block::Block;
use crate::plan::{ItemKind, Plan, PlanItem};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PageRole {
    Cover,
    Lyric,
    #[default]
    Free,
    Other(String),
}

impl PageRole {
    pub fn as_str(&self) -> &str {
        match self {
            PageRole::Cover => "cover",
            PageRole::Lyric => "lyric",
            PageRole::Free => "free",
            PageRole::Other(s) => s,
        }
    }
    pub fn parse(s: &str) -> PageRole {
        match s {
            "cover" => PageRole::Cover,
            "lyric" => PageRole::Lyric,
            "free" => PageRole::Free,
            other => PageRole::Other(other.to_string()),
        }
    }
}

impl Serialize for PageRole {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PageRole {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(PageRole::parse(&s))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct V2Page {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub role: PageRole,
    #[serde(default, rename = "sectionId")]
    pub section_id: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn free_page() -> V2Page {
    V2Page {
        id: hc_base::ids::gen_id("page_"),
        role: PageRole::Free,
        section_id: None,
        extra: Map::new(),
    }
}

/// 6.3 `cleanVerse`：经文原文里偶尔夹 HTML 标签，展示前去掉。
fn clean_verse_text(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut in_tag = false;
    for ch in t.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// 节号转上标（6.3 `supNo`）：1 → ¹、12 → ¹²。
fn superscript_no(v: Option<&Value>) -> String {
    let s = match v {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        _ => return String::new(),
    };
    const SUP: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    s.chars()
        .map(|c| {
            if c.is_ascii_digit() {
                SUP[(c as u8 - b'0') as usize]
            } else {
                c
            }
        })
        .collect()
}

fn is_sup_digit(c: char) -> bool {
    matches!(c, '⁰' | '¹' | '²' | '³' | '⁴' | '⁵' | '⁶' | '⁷' | '⁸' | '⁹')
}

fn sup_to_num(s: &str) -> Option<i64> {
    let mut out = String::new();
    for c in s.chars() {
        out.push(match c {
            '⁰' => '0',
            '¹' => '1',
            '²' => '2',
            '³' => '3',
            '⁴' => '4',
            '⁵' => '5',
            '⁶' => '6',
            '⁷' => '7',
            '⁸' => '8',
            '⁹' => '9',
            _ => return None,
        });
    }
    out.parse().ok()
}

/// 6.3 `bibleVerseTexts`：每节展示文本（节号上标 + 正文）。
/// 旧数据把整章合成一节（正文里嵌上标节号）时按上标切成各节。
pub fn bible_verse_texts(item: &PlanItem) -> Vec<String> {
    let verses = item.verses();
    if verses.is_empty() {
        return Vec::new();
    }
    let first_text = clean_verse_text(verses[0].t());
    // 整章合并写法：第一节正文里已经带上标节号，且覆盖首末节号
    let chars: Vec<char> = first_text.chars().collect();
    let mut marks: Vec<(usize, usize)> = Vec::new(); // (start, end) of sup digit runs
    let mut i = 0;
    while i < chars.len() {
        if is_sup_digit(chars[i]) {
            let start = i;
            while i < chars.len() && is_sup_digit(chars[i]) {
                i += 1;
            }
            marks.push((start, i));
        } else {
            i += 1;
        }
    }
    if verses.len() > 1 && marks.len() >= verses.len() {
        let first_no = verses[0].fields.get("v").and_then(Value::as_i64);
        let last_no = verses[verses.len() - 1]
            .fields
            .get("v")
            .and_then(Value::as_i64);
        let has = |no: Option<i64>| {
            no.is_some_and(|n| {
                marks.iter().any(|(s, e)| {
                    let m: String = chars[*s..*e].iter().collect();
                    sup_to_num(&m) == Some(n)
                })
            })
        };
        if has(first_no) && has(last_no) {
            let mut segs: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
            for (k, (s, e)) in marks.iter().enumerate() {
                let no_txt: String = chars[*s..*e].iter().collect();
                let no = match sup_to_num(&no_txt) {
                    Some(n) => n,
                    None => continue,
                };
                let body_start = *e;
                let body_end = marks.get(k + 1).map(|(ns, _)| *ns).unwrap_or(chars.len());
                let seg: String = chars[body_start..body_end].iter().collect();
                let seg = seg.trim().to_string();
                if !seg.is_empty() {
                    segs.entry(no).or_insert(seg);
                }
            }
            return verses
                .iter()
                .map(|v| {
                    let sup = superscript_no(v.fields.get("v"));
                    let body = segs.get(&v.v()).cloned().unwrap_or_else(|| {
                        let t = clean_verse_text(v.t());
                        t.trim_start_matches(is_sup_digit).trim().to_string()
                    });
                    format!("{sup}{body}")
                })
                .collect();
        }
    }
    verses
        .iter()
        .map(|v| {
            let has_no = matches!(
                v.fields.get("v"),
                Some(Value::Number(_)) | Some(Value::String(_))
            );
            let sup = if has_no {
                superscript_no(v.fields.get("v"))
            } else {
                String::new()
            };
            format!("{sup}{}", clean_verse_text(v.t()))
        })
        .collect()
}

/// 经文项是否已套「带整页字块（face）」的模板：layout=free + tplLayout + blocks 非空（6.3 `isFixed` 同口径）。
pub fn bible_is_fixed(item: &PlanItem) -> bool {
    item.kind() == ItemKind::Bible
        && item.get_str("layout") == Some("free")
        && item.get_bool("tplLayout").unwrap_or(false)
        && item.get_array("blocks").is_some_and(|a| !a.is_empty())
}

/// 6.3 `biblePagePlan`：按正文块的 字号/行距/宽/高 把各节装进每页（固定 1920×1080 量）。
/// 返回 (每页文本, 每节所在页)。没有节时返回一页空串。
fn bible_page_plan(item: &PlanItem) -> (Vec<String>, Vec<usize>) {
    let texts = bible_verse_texts(item);
    if texts.is_empty() {
        return (vec![String::new()], Vec::new());
    }
    let blocks = item.get_array("blocks");
    let body = blocks.and_then(|arr| {
        arr.iter()
            .find(|b| b.get("role").and_then(Value::as_str) == Some("body"))
            .or_else(|| arr.first())
    });
    let num = |key: &str, d: f64| -> f64 {
        body.and_then(|b| b.get(key))
            .and_then(|v| match v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            })
            .unwrap_or(d)
    };
    let fs = num("fs", 4.8);
    let lh = num("lh", 1.2);
    let w = num("w", 95.0);
    let h = num("h", 80.0);
    const W: f64 = 1920.0;
    const H: f64 = 1080.0;
    let fpx = fs / 100.0 * W;
    let usable = (W * w / 100.0 * 0.96).max(60.0);
    let bh = H * h / 100.0;
    let max_rows = ((bh / (fpx * lh)) * 0.98).floor().max(1.0);
    // 100px 字号下的近似字宽（与 6.3 canvas measureText + Microsoft YaHei 同口径：
    // 汉字/全角标点 1em、ASCII 约 0.56em、空格 0.3em）
    let width_100 = |s: &str| -> f64 {
        s.chars()
            .map(|c| {
                if c == ' ' {
                    30.0
                } else if (c as u32) < 128 {
                    56.0
                } else {
                    100.0
                }
            })
            .sum::<f64>()
            .max(1.0)
    };
    let mut chunks: Vec<String> = Vec::new();
    let mut per_verse: Vec<usize> = Vec::with_capacity(texts.len());
    let mut cur = String::new();
    let mut rows = 0.0_f64;
    let mut idx = 0usize;
    for t in &texts {
        let px = width_100(t);
        let r = ((px * fpx / 100.0) / usable).ceil().max(1.0);
        if !cur.is_empty() && rows + r > max_rows {
            chunks.push(std::mem::take(&mut cur));
            idx += 1;
            rows = 0.0;
        }
        per_verse.push(idx);
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(t);
        rows += r;
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    if chunks.is_empty() {
        chunks.push(String::new());
    }
    (chunks, per_verse)
}

/// 经文分页文本（6.3 `bibleChunks`）：自由排版经文按字块容量分页，老经文按每页 4 节。
pub fn bible_chunks(item: &PlanItem) -> Vec<String> {
    if bible_is_fixed(item) {
        bible_page_plan(item).0
    } else {
        let texts = bible_verse_texts(item);
        if texts.is_empty() {
            return vec![String::new()];
        }
        texts.chunks(4).map(|c| c.join(" ")).collect()
    }
}

/// item → 页面列表：有 `v2Pages` 以它为准；没有就按类型推导（docs/01 P1-2）。
pub fn build_pages(item: &PlanItem) -> Vec<V2Page> {
    let fixed_bible = bible_is_fixed(item);
    if let Some(arr) = item.get_array("v2Pages") {
        let mut pages: Vec<V2Page> = arr
            .iter()
            .filter_map(|v| serde_json::from_value(v.clone()).ok())
            .collect();
        if !pages.is_empty() {
            if fixed_bible {
                // 经文套了 face 模板后页数按字块容量分页走（6.3 pagesOf → bibleChunks），
                // 旧数据里按“4 节一页”存的 v2Pages 可能多也可能少，这里按实际分页对齐。
                let n = bible_chunks(item).len().max(1);
                if pages.len() > n {
                    pages.truncate(n);
                }
                while pages.len() < n {
                    let mut pg = pages.last().cloned().unwrap_or_else(free_page);
                    pg.id = hc_base::ids::gen_id("page_");
                    pages.push(pg);
                }
            }
            return pages;
        }
    }
    match item.kind() {
        ItemKind::Poem => {
            let secs = item.sections();
            if secs.is_empty() {
                return vec![free_page()];
            }
            let mut pages = vec![V2Page {
                id: hc_base::ids::gen_id("page_"),
                role: PageRole::Cover,
                section_id: None,
                extra: Map::new(),
            }];
            for i in 0..secs.len() {
                pages.push(V2Page {
                    id: hc_base::ids::gen_id("page_"),
                    role: PageRole::Lyric,
                    section_id: Some(format!("sec_{}", i + 1)),
                    extra: Map::new(),
                });
            }
            pages
        }
        ItemKind::Bible => {
            if fixed_bible {
                let n = bible_chunks(item).len().max(1);
                return (0..n).map(|_| free_page()).collect();
            }
            let n = item.verses().len().max(1);
            let pages = n.div_ceil(4);
            (0..pages).map(|_| free_page()).collect()
        }
        ItemKind::Text => {
            let lines = item.get_array("lines").map(Vec::len).unwrap_or(0);
            let blocks = item.get_array("pageTextBlocks").map(Vec::len).unwrap_or(0);
            let n = lines.max(blocks).max(1);
            (0..n).map(|_| free_page()).collect()
        }
        _ => vec![free_page()],
    }
}

#[derive(Debug, Clone, Default)]
pub struct PageContent {
    pub role: PageRole,
    pub bg: String,
    pub bg_color: Option<String>,
    pub title: Option<String>,
    pub lines: Vec<String>,
    pub blocks: Vec<Block>,
    pub section_index: Option<usize>,
}

/// 按 6.3 的 `z` 升序绘制（缺 z 视为 0，稳定排序保留原数组顺序）。
fn sort_by_z(mut v: Vec<Block>) -> Vec<Block> {
    v.sort_by(|a, b| {
        let z = |x: &Block| x.get("z").and_then(Value::as_f64).unwrap_or(0.0);
        z(a).partial_cmp(&z(b)).unwrap_or(std::cmp::Ordering::Equal)
    });
    v
}

fn str_at(arr_key: &str, item: &PlanItem, idx: usize) -> Option<String> {
    item.get_array(arr_key)
        .and_then(|a| a.get(idx))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// 取某页的展示内容（P1 版：标题/行/块/背景；渲染细节在 hc-stage 再加工）。
pub fn page_content(plan: &Plan, item_idx: usize, page_idx: usize) -> Option<PageContent> {
    let item = plan.item(item_idx)?;
    let pages = build_pages(item);
    let page = pages.get(page_idx)?;

    let page_bg = str_at("pageBgs", item, page_idx).unwrap_or_default();
    let bg = if !page_bg.is_empty() {
        page_bg
    } else {
        item.get_str("bg").unwrap_or("").to_string()
    };
    let bg_color = str_at("pageBgColors", item, page_idx)
        .filter(|s| !s.is_empty())
        .or_else(|| item.get_str("bgColor").map(str::to_string));

    let mut out = PageContent {
        role: page.role.clone(),
        bg,
        bg_color: bg_color.clone(),
        ..Default::default()
    };

    // P7-8：任何页只要显式写了非空 `pageTextBlocks[page]`（逐字编辑/自由排版写入），就按自由块渲染，
    // 不再走 cover 标题 / lyric lines 的默认排版（否则块和默认文字会叠在一起画）。
    let explicit_blocks: Vec<Block> = item
        .get_array("pageTextBlocks")
        .and_then(|a| a.get(page_idx))
        .and_then(Value::as_array)
        .map(|arr| {
            sort_by_z(
                arr.iter()
                    .filter_map(|v| Block::from_value(v.clone()))
                    .collect(),
            )
        })
        .unwrap_or_default();
    if !explicit_blocks.is_empty() {
        out.blocks = explicit_blocks;
        return Some(out);
    }

    match &page.role {
        PageRole::Cover => out.title = Some(item.name().to_string()),
        PageRole::Lyric => {
            let idx = page
                .section_id
                .as_deref()
                .and_then(|s| s.strip_prefix("sec_"))
                .and_then(|n| n.parse::<usize>().ok())
                .map(|n| n.saturating_sub(1));
            if let Some(sections) = item.get_array("sections") {
                if let Some(i) = idx {
                    if let Some(sec) = sections.get(i).and_then(|v| {
                        serde_json::from_value::<crate::plan::Section>(v.clone()).ok()
                    }) {
                        out.lines = sec.lines;
                        if !sec.label.is_empty() {
                            out.title = Some(sec.label);
                        }
                    }
                }
            }
            out.section_index = idx;
        }
        _ => {
            // 经文套了带 face 字块的模板（layout=free + blocks）：屏幕上画的是节目级自由字块，
            // 每页把 title 块换成经卷名、body 块换成该页那段经文（6.3 自由排版经文同口径）。
            if item.kind() == ItemKind::Bible && bible_is_fixed(item) {
                let chunks = bible_chunks(item);
                let k = page_idx.min(chunks.len().saturating_sub(1));
                let override_t = item
                    .get_array("pageTexts")
                    .and_then(|a| a.get(page_idx))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let body_text = override_t
                    .map(str::to_string)
                    .unwrap_or_else(|| chunks.get(k).cloned().unwrap_or_default());
                let title_text = item
                    .get_str("ref")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| item.name())
                    .to_string();
                let mut blocks: Vec<Block> = item
                    .get_array("blocks")
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| Block::from_value(v.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                for b in blocks.iter_mut() {
                    if b.kind() != "text" {
                        continue;
                    }
                    match b.role() {
                        "title" => {
                            b.fields
                                .insert("text".into(), Value::String(title_text.clone()));
                        }
                        "body" => {
                            b.fields
                                .insert("text".into(), Value::String(body_text.clone()));
                        }
                        _ => {}
                    }
                }
                out.blocks = sort_by_z(blocks);
                return Some(out);
            }
            // P7-9B：经文项按每页 4 节铺行（`verses[page*4 .. +4]`，有节号 `v` 前缀 "v t"）
            if out.lines.is_empty() && item.kind() == ItemKind::Bible {
                out.lines = item
                    .verses()
                    .iter()
                    .skip(page_idx.saturating_mul(4))
                    .take(4)
                    .filter_map(|v| {
                        let t = v.fields.get("t").and_then(|x| x.as_str())?.trim();
                        if t.is_empty() {
                            return None;
                        }
                        let no = v
                            .fields
                            .get("v")
                            .and_then(|x| match x {
                                Value::String(s) => Some(s.clone()),
                                Value::Number(n) => Some(n.to_string()),
                                _ => None,
                            })
                            .filter(|s| !s.is_empty());
                        Some(match no {
                            Some(n) => format!("{n} {t}"),
                            None => t.to_string(),
                        })
                    })
                    .collect();
            }
            if let Some(blocks) = item
                .get_array("pageTextBlocks")
                .and_then(|a| a.get(page_idx))
            {
                if let Some(arr) = blocks.as_array() {
                    out.blocks = sort_by_z(
                        arr.iter()
                            .filter_map(|v| Block::from_value(v.clone()))
                            .collect(),
                    );
                }
            }
            if out.blocks.is_empty() {
                if let Some(line) = str_at("lines", item, page_idx) {
                    if !line.is_empty() {
                        out.lines = vec![line];
                    }
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Plan;

    fn fixture_plan() -> Plan {
        let raw = std::fs::read(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/old-data/plan.json"),
        )
        .unwrap();
        Plan::load_bytes(&raw).unwrap()
    }

    #[test]
    fn page_content_for_poem_cover_and_body() {
        let plan = fixture_plan();
        let idx = plan
            .items
            .iter()
            .position(|i| i.kind() == ItemKind::Poem)
            .unwrap();
        let cover = page_content(&plan, idx, 0).unwrap();
        assert_eq!(cover.title.as_deref(), Some("一件礼物"));
        let body = page_content(&plan, idx, 1).unwrap();
        assert_eq!(body.section_index, Some(0));
        assert_eq!(body.lines[0], "有一件礼物 你收到没有？");
    }

    #[test]
    fn derived_pages_when_v2pages_missing() {
        let mut item = PlanItem::new(ItemKind::Poem, "测试");
        item.set(
            "sections",
            serde_json::json!([
                {"label":"主歌","no":1,"lines":["a","b"]},
                {"label":"副歌","no":2,"lines":["c"]}
            ]),
        );
        let pages = build_pages(&item);
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[0].role, PageRole::Cover);
        assert_eq!(pages[2].section_id.as_deref(), Some("sec_2"));
    }

    #[test]
    fn bible_fixed_face_template_paginates_and_fills_blocks_per_page() {
        // 经文套带 face 字块的模板（6.3 layout=free + tplLayout + blocks）：分页按字块容量走，
        // 每页标题块=经卷名、正文块=该页经文（上标节号）。
        let mut it = PlanItem::new(ItemKind::Bible, "创世记 1");
        let mut verses = Vec::new();
        for v in 1..=8 {
            verses.push(serde_json::json!({"v": v, "t": format!("第{v}节 这是一段足够长的经文用来验证分页和字块填充是否正确。")}));
        }
        it.set("verses", serde_json::Value::Array(verses));
        it.set("layout", "free");
        it.set("tplLayout", true);
        it.set(
            "blocks",
            serde_json::json!([
                {"type":"text","role":"title","x":1.43,"y":1.28,"w":95,"fs":4.2,"color":"#ffffff","font":"Microsoft YaHei","align":"center","lh":1.2,"bold":true,"text":""},
                {"type":"text","role":"body","x":1.43,"y":11.54,"w":98.57,"fs":4.2,"color":"#ffffff","font":"Microsoft YaHei","align":"left","lh":1.2,"bold":true,"text":"","h":85.44}
            ]),
        );
        assert!(bible_is_fixed(&it));
        let chunks = bible_chunks(&it);
        assert!(
            chunks.len() >= 2,
            "8 节长经文应按字块容量分成多页: {chunks:?}"
        );
        let pages = build_pages(&it);
        assert_eq!(pages.len(), chunks.len(), "固定模板经文的页数跟着分页走");
        let mut plan = Plan::default();
        plan.items.push(it);
        let p0 = page_content(&plan, 0, 0).unwrap();
        assert_eq!(
            p0.blocks.len(),
            2,
            "经文页应返回自由排版字块（不再走 lines 兜底）"
        );
        assert_eq!(p0.blocks[0].role(), "title");
        assert_eq!(
            p0.blocks[0].get("text").and_then(Value::as_str),
            Some("创世记 1")
        );
        let body0 = p0.blocks[1].get("text").and_then(Value::as_str).unwrap();
        assert_eq!(p0.blocks[1].role(), "body");
        assert!(
            body0.starts_with('¹'),
            "正文块带 6.3 同口径上标节号: {body0}"
        );
        assert!(body0.contains("第1节"));
        let last = chunks.len() - 1;
        let pn = page_content(&plan, 0, last).unwrap();
        let body_n = pn.blocks[1].get("text").and_then(Value::as_str).unwrap();
        assert!(body_n.contains("第8节"), "最后一页要装到最后几节: {body_n}");
        assert_ne!(body0, body_n, "每页正文块文本随页变化");
        // 老经文（没有 face 字块）仍按每页 4 节、返回 lines，行为不变
        let mut old = PlanItem::new(ItemKind::Bible, "老经文");
        old.set(
            "verses",
            serde_json::json!([{"v":1,"t":"起初，神创造天地。"},{"v":2,"t":"地是空虚混沌。"}]),
        );
        assert!(!bible_is_fixed(&old));
        let mut plan2 = Plan::default();
        plan2.items.push(old);
        let old0 = page_content(&plan2, 0, 0).unwrap();
        assert!(old0.blocks.is_empty());
        assert_eq!(old0.lines[0], "1 起初，神创造天地。");
    }

    #[test]
    fn bible_pages_show_four_verses_per_page_with_numbers() {
        let mut it = PlanItem::new(ItemKind::Bible, "创世记 1:1-5");
        it.set(
            "verses",
            serde_json::json!([
                {"v": 1, "t": "起初，神创造天地。"},
                {"v": "2", "t": "地是空虚混沌。"},
                {"t": "没有节号的一节"},
                {"v": 4, "t": "神看光是好的。"},
                {"v": 5, "t": "神称光为昼。"}
            ]),
        );
        assert_eq!(build_pages(&it).len(), 2);
        let mut plan = Plan::default();
        plan.items.push(it);
        let p0 = page_content(&plan, 0, 0).unwrap();
        assert_eq!(p0.lines.len(), 4);
        assert_eq!(p0.lines[0], "1 起初，神创造天地。");
        assert_eq!(p0.lines[1], "2 地是空虚混沌。");
        assert_eq!(p0.lines[2], "没有节号的一节");
        assert_eq!(p0.lines[3], "4 神看光是好的。");
        let p1 = page_content(&plan, 0, 1).unwrap();
        assert_eq!(p1.lines, vec!["5 神称光为昼。".to_string()]);
    }
}
