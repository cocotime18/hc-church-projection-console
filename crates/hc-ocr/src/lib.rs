//! 歌谱 OCR 过滤 / 分行 / 打页（P9-3）。照旧版 `renderer/console/03-lyrics-p1.js`、`03-lyrics-p2.js` 的规则移植：
//! - 过滤：和弦（Am / C/E / F/G / Bb / G7 / N.C）、节奏 X、简谱数字、调号/拍号/速度、副歌/主歌等标签（单独切段）、
//!   词曲/制谱/版权/页脚；保留带汉字或英文词的歌词行；
//! - 按坐标聚行（容差 ≈ 字高 0.36，上限 15px）→ 找歌词起始行 → 标题猜名 → 逐行清洗；
//! - 打页：逗号/句号/顿号/分号换空格，其余标点保留；主歌/副歌等标签单独成段；每页 2–4 行。
//!
//! 输入契约沿用旧 `tools/ocr_words.ps1`：`{width, height, words:[{t,x,y,w,h}]}`；
//! 输出：`{title, lines:[...], pages:[[line,...], ...]}`（`title/pages` 为旧加歌契约）。
#![allow(unsafe_code)] // SAFETY: 本 crate 是系统封装层，unsafe 处必须写 // SAFETY: 注释（见 docs/03 §6）

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const CRATE_READY: bool = true;

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct Word {
    #[serde(rename = "t", default)]
    pub t: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct OcrResult {
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub words: Vec<Word>,
}

fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

pub fn han_count(s: &str) -> usize {
    s.chars().filter(|c| is_cjk(*c)).count()
}

pub fn text_count(s: &str) -> usize {
    s.chars()
        .filter(|c| is_cjk(*c) || c.is_ascii_alphanumeric())
        .count()
}

pub fn clean_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{00a0}' => out.push(' '),
            '\u{200b}'..='\u{200d}' | '\u{feff}' => {}
            c if c.is_whitespace() => out.push(' '),
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn is_punct(s: &str) -> bool {
    let t = clean_text(s);
    !t.is_empty()
        && t.chars()
            .all(|c| "，。！？、；：,.!?;:—…·（）()《》〈〉“”‘’".contains(c))
}

pub fn is_bar_noise(s: &str) -> bool {
    let t = clean_text(s);
    !t.is_empty() && t.chars().all(|c| "丨|｜".contains(c))
}

/// 和弦：`[A-G][#♯b♭]?(quality)?[0-9]?(/[A-G][#♯b♭]?)?` 或 `N.C.`（括号可包）。
pub fn is_chord(s: &str) -> bool {
    let t = clean_text(s);
    let mut t = t.trim_matches(|c| "（）()[]【】".contains(c)).trim();
    t = t.trim_matches(|c| "，,。；;：:".contains(c)).trim();
    if t.is_empty() {
        return false;
    }
    let low = t.to_ascii_lowercase();
    if low == "n.c" || low == "nc" || low == "n.c." {
        return true;
    }
    let cs: Vec<char> = t.chars().collect();
    let mut i = 0usize;
    if !cs[i].is_ascii_alphabetic() || !('A'..='G').contains(&cs[i].to_ascii_uppercase()) {
        return false;
    }
    i += 1;
    if i < cs.len() && "#♯b♭".contains(cs[i]) {
        i += 1;
    }
    let mut q = String::new();
    while i < cs.len() && cs[i].is_ascii_alphabetic() {
        q.push(cs[i].to_ascii_lowercase());
        i += 1;
    }
    let rest: String = cs[i..].iter().collect::<String>().to_ascii_lowercase();
    if rest.starts_with("dom") {
        i += 3;
    } else {
        const QS: [&str; 10] = [
            "", "m", "maj", "min", "dim", "aug", "sus", "sus2", "sus4", "add",
        ];
        if !QS.contains(&q.as_str()) {
            return false;
        }
    }
    while i < cs.len() && cs[i].is_ascii_digit() {
        i += 1;
    }
    if i < cs.len() && cs[i] == '/' {
        i += 1;
        if i >= cs.len()
            || !cs[i].is_ascii_alphabetic()
            || !('A'..='G').contains(&cs[i].to_ascii_uppercase())
        {
            return false;
        }
        i += 1;
        if i < cs.len() && "#♯b♭".contains(cs[i]) {
            i += 1;
        }
    }
    i == cs.len()
}

/// 节奏 X / 小节线 / 拍号数字（如 `1/4`、`2`）。
pub fn is_rhythm(s: &str) -> bool {
    let t = clean_text(s);
    if t.is_empty() {
        return false;
    }
    let chars: Vec<char> = t.chars().collect();
    if chars.len() == 1 && "Xx×✕✖".contains(chars[0]) {
        return true;
    }
    if is_bar_noise(&t) {
        return true;
    }
    let parts: Vec<&str> = t.split('/').collect();
    parts.len() <= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// 调号/拍号/速度/段落英文/跳转注记/经文章节引用/页码——都不是歌词。
pub fn is_meta(s: &str) -> bool {
    let t = clean_text(s);
    if t.is_empty() {
        return true;
    }
    let cs: Vec<char> = t.chars().collect();
    if cs.len() >= 3 && ('1'..='7').contains(&cs[0]) && (cs[1] == '=' || cs[1] == '＝') {
        return true;
    }
    if cs.len() >= 3
        && ('A'..='G').contains(&cs[0].to_ascii_uppercase())
        && (cs[1] == '=' || cs[1] == '＝')
        && ('1'..='7').contains(&cs[2])
    {
        return true;
    }
    if let Some((a, b)) = t.split_once('/') {
        let a = a.trim();
        let b = b.trim();
        if !a.is_empty()
            && !b.is_empty()
            && a.len() <= 2
            && a.chars().all(|c| c.is_ascii_digit())
            && b.chars().all(|c| c.is_ascii_digit())
        {
            return true;
        }
    }
    if "♩♪♭♯".contains(cs[0]) {
        return true;
    }
    let trimmed = t.trim_start_matches(|c| "（(【[] ".contains(c));
    let trimmed_low = trimmed.to_ascii_lowercase();
    for p in [
        "bridge",
        "chorus",
        "verse",
        "intro",
        "outro",
        "pre-chorus",
        "pre chorus",
        "refrain",
    ] {
        if trimmed_low.starts_with(p) {
            return true;
        }
    }
    for p in [
        "预副歌",
        "副歌",
        "主歌",
        "桥段",
        "尾奏",
        "前奏",
        "间奏",
        "尾声",
    ] {
        if trimmed.starts_with(p) {
            return true;
        }
    }
    let low = t.to_ascii_lowercase();
    for p in [
        "to chorus",
        "to verse",
        "to bridge",
        "to intro",
        "to outro",
        "to coda",
    ] {
        if low.contains(p) {
            return true;
        }
    }
    if t.contains('先') && t.contains('后') && t.chars().any(|c| ('A'..='G').contains(&c)) {
        return true;
    }
    const BOOK_CH: &str = "诗林罗约创出利民申书士撒王代拉斯伯太可路徒加弗腓西帖提多门来雅彼犹启";
    if t.chars().count() < 32 {
        let mut it = t.chars();
        if let Some(first) = it.next() {
            if BOOK_CH.contains(first) {
                if let Some(second) = it.next() {
                    if second == '：' || second == ':' || second.is_ascii_digit() {
                        return true;
                    }
                }
            }
        }
    }
    let bare: String = t.chars().filter(|c| !" -—–·第页".contains(*c)).collect();
    !bare.is_empty()
        && bare
            .chars()
            .all(|c| c.is_ascii_digit() || "一二三四五六七八九十".contains(c))
}

pub fn is_adlib(s: &str) -> bool {
    let t = clean_text(s).to_lowercase();
    let t = t.trim_matches(|c| "，,。.!！".contains(c));
    t == "woah" || t == "whoa"
}

pub fn is_noise_word(s: &str) -> bool {
    let t = clean_text(s);
    if t.is_empty() || is_punct(&t) || is_bar_noise(&t) {
        return true;
    }
    is_rhythm(&t) || is_meta(&t) || is_chord(&t) || is_adlib(&t)
}

/// 署名/版权/制作/页脚行。
pub fn is_credit_line(s: &str) -> bool {
    let t = clean_text(s);
    if t.is_empty() {
        return true;
    }
    let tr = t.trim_start_matches(|c| "（(【[] ".contains(c));
    for p in [
        "作词", "作曲", "编曲", "词曲", "演唱", "歌手", "制作", "监制", "出品", "发行", "录音",
        "混音", "和声", "排版", "校对",
    ] {
        if let Some(rest) = tr.strip_prefix(p) {
            if rest.starts_with(':') || rest.starts_with('：') || rest.starts_with(' ') {
                return true;
            }
        }
    }
    const HARD: [&str; 17] = [
        "火把音乐",
        "火把音樂",
        "专辑",
        "專輯",
        "制作团队",
        "製作團隊",
        "制谱",
        "歌谱制作",
        "参照原版",
        "原版音频",
        "无商业",
        "勿翻印",
        "公众号",
        "版权",
        "翻印",
        "转载",
        "欢迎关注",
    ];
    if HARD.iter().any(|k| t.contains(k)) {
        return true;
    }
    let low = t.to_lowercase();
    for k in [
        "words and music",
        "words by",
        "music by",
        "lyrics by",
        "arranged by",
        "composed by",
        "copyright",
        "all rights reserved",
        "reprinted by permission",
    ] {
        if low.contains(k) {
            return true;
        }
    }
    t.contains("词曲") || t.contains("编曲") || t.contains("作曲") || t.contains("作词")
}

/// 拆分段落标签：`副歌` / `副歌 1:` / `(Chorus)` / `主歌A 歌词…` → `(label, 余下文本)`。
pub fn split_label(s: &str) -> (String, String) {
    let t = clean_text(s);
    let trimmed = t.trim_start_matches(|c| "（(【[] ".contains(c));
    let table: [(&str, &str); 14] = [
        ("预副歌", "预副歌"),
        ("副歌", "副歌"),
        ("主歌", "主歌"),
        ("桥段", "桥段"),
        ("尾奏", "尾声"),
        ("前奏", "前奏"),
        ("间奏", "间奏"),
        ("尾声", "尾声"),
        ("pre-chorus", "预副歌"),
        ("pre chorus", "预副歌"),
        ("chorus", "副歌"),
        ("verse", "主歌"),
        ("bridge", "桥段"),
        ("intro", "前奏"),
    ];
    for (key, zh) in table {
        let matched = if key.is_ascii() {
            trimmed.to_ascii_lowercase().starts_with(key)
        } else {
            trimmed.starts_with(key)
        };
        if !matched {
            continue;
        }
        let after = &trimmed[key.len()..];
        // 数字/中文数字后缀归标签（主歌2 / Verse3 / 主歌二），其余当余下歌词
        let num_len = after
            .chars()
            .take_while(|c| c.is_ascii_digit() || "一二三四五六七八九十".contains(*c))
            .map(char::len_utf8)
            .sum::<usize>();
        let rest = after[num_len..]
            .trim_start_matches(|c| " ）)】]:：-—".contains(c))
            .trim_start_matches(|c| " :：-—".contains(c));
        return (zh.to_string(), clean_text(rest));
    }
    (String::new(), t)
}

fn has_label_prefix(s: &str) -> bool {
    !split_label(s).0.is_empty()
}

pub fn label_from_words(words: &[Word]) -> Option<(String, String)> {
    for w in words {
        let (lab, rest) = split_label(&w.t);
        if !lab.is_empty() {
            return Some((lab, rest));
        }
    }
    let joined = join_words(words, false);
    let (lab, rest) = split_label(&joined);
    if !lab.is_empty() {
        Some((lab, rest))
    } else {
        None
    }
}

/// 拼词：中文直接相连；英文/数字交界补空格；`allow_gap` 时按大空档补一个空格。
pub fn join_words(words: &[Word], allow_gap: bool) -> String {
    let mut out = String::new();
    let mut prev: Option<&Word> = None;
    for w in words {
        let t = clean_text(&w.t);
        if t.is_empty() {
            continue;
        }
        if out.is_empty() {
            out.push_str(&t);
            prev = Some(w);
            continue;
        }
        let a = out.chars().last().unwrap_or(' ');
        let b = t.chars().next().unwrap_or(' ');
        let no_space_before = "，。！？、；：,.!?;:—…·）)】》”’".contains(b);
        let no_space_after = "（(【《“‘".contains(a);
        let latin = a.is_ascii_alphanumeric() || b.is_ascii_alphanumeric();
        let mut big_gap = false;
        if allow_gap {
            if let Some(p) = prev {
                let gap = w.x - (p.x + p.w);
                let threshold = (p.h.max(w.h) * 0.55).max(10.0);
                let prev_end = clean_text(&p.t).chars().last().unwrap_or(' ');
                let ok_prev = is_cjk(prev_end) || prev_end.is_ascii_alphanumeric();
                let ok_b = is_cjk(b) || b.is_ascii_alphanumeric();
                if ok_prev && ok_b && gap > threshold {
                    big_gap = true;
                }
            }
        }
        if big_gap || (latin && !no_space_before && !no_space_after) {
            out.push(' ');
        }
        out.push_str(&t);
        prev = Some(w);
    }
    clean_text(&out)
}

#[derive(Debug, Clone)]
pub struct Row {
    pub words: Vec<Word>,
    pub cy: f64,
    pub max_h: f64,
    pub extent: f64,
    pub han: usize,
    pub text_count: usize,
    pub x0: f64,
    pub x1: f64,
}

/// 按竖直中心聚行（容差 max(8, min(15, 字高*0.36))，双排歌词不并行）。
pub fn rows(words: &[Word]) -> Vec<Row> {
    let mut items: Vec<(Word, f64)> = words
        .iter()
        .filter(|w| !w.t.is_empty() && (text_count(&w.t) > 0 || is_punct(&w.t)))
        .map(|w| (w.clone(), w.y + w.h / 2.0))
        .collect();
    items.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.x.total_cmp(&b.0.x)));
    let mut groups: Vec<(f64, f64, Vec<Word>)> = Vec::new();
    for (w, cy) in items {
        let mut placed = false;
        if let Some(last) = groups.last_mut() {
            let tol = (15.0_f64).min((last.1.max(w.h) * 0.36).max(8.0));
            if (cy - last.0).abs() <= tol {
                let n = last.2.len() as f64;
                last.0 = (last.0 * n + cy) / (n + 1.0);
                last.2.push(w.clone());
                last.1 = last.1.max(w.h);
                placed = true;
            }
        }
        if !placed {
            groups.push((cy, w.h, vec![w]));
        }
    }
    groups
        .into_iter()
        .map(|(cy, max_h, mut ws)| {
            ws.sort_by(|a, b| a.x.total_cmp(&b.x));
            let x0 = ws.iter().map(|w| w.x).fold(f64::INFINITY, f64::min);
            let x1 = ws
                .iter()
                .map(|w| w.x + w.w)
                .fold(f64::NEG_INFINITY, f64::max);
            let han: usize = ws.iter().map(|w| han_count(&w.t)).sum();
            let tc: usize = ws.iter().map(|w| text_count(&w.t)).sum();
            Row {
                words: ws,
                cy,
                max_h,
                extent: (x1 - x0).max(0.0),
                han,
                text_count: tc,
                x0,
                x1,
            }
        })
        .collect()
}

/// 真英文词：≥3 字母，去掉简谱字形 i/l/1/0/o 后仍 ≥2 字母且有元音+辅音。
fn is_latin_word(t: &str) -> bool {
    let check = |w: &str| -> bool {
        if w.len() < 3 {
            return false;
        }
        let core: String = w.chars().filter(|c| !"iIlL1|0oO".contains(*c)).collect();
        if core.len() < 2 {
            return false;
        }
        let has_vowel = core.chars().any(|c| "aeiouAEIOU".contains(c));
        let has_cons = core
            .chars()
            .any(|c| c.is_ascii_alphabetic() && !"aeiouAEIOU".contains(c));
        has_vowel && has_cons
    };
    let mut run = String::new();
    for c in t.chars() {
        if c.is_ascii_alphabetic() {
            run.push(c);
        } else {
            if check(&run) {
                return true;
            }
            run.clear();
        }
    }
    check(&run)
}

pub fn row_is_noise(words: &[Word]) -> bool {
    let meaningful: Vec<Word> = words
        .iter()
        .filter(|w| !is_punct(&w.t) && !is_bar_noise(&w.t))
        .cloned()
        .collect();
    if meaningful.is_empty() {
        return true;
    }
    let text = join_words(&meaningful, false);
    if is_meta(&text) || is_credit_line(&text) {
        return true;
    }
    if meaningful.iter().all(|w| is_noise_word(&w.t)) {
        return true;
    }
    let han = han_count(&text);
    let latin = text
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| is_latin_word(w))
        .count();
    let alnum = text_count(&text).max(1);
    if han == 0 && latin == 0 {
        return true;
    }
    if han > 0 && latin == 0 && (han as f64 / alnum as f64) < 0.4 {
        return true;
    }
    if han == 0 {
        let digits = text.chars().filter(|c| c.is_ascii_digit()).count();
        if digits as f64 / alnum as f64 >= 0.5 {
            return true;
        }
        let upper = text.chars().filter(|c| c.is_ascii_uppercase()).count();
        let alpha = text
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .count()
            .max(1);
        if upper as f64 / alpha as f64 >= 0.35 {
            return true;
        }
        let toks: Vec<&str> = text.split_whitespace().collect();
        if !toks.is_empty() && toks.iter().filter(|t| is_chord(t)).count() * 2 >= toks.len() {
            return true;
        }
    }
    false
}

pub fn row_has_lyrics(words: &[Word]) -> bool {
    let meaningful: Vec<Word> = words
        .iter()
        .filter(|w| !is_noise_word(&w.t))
        .cloned()
        .collect();
    if meaningful.is_empty() {
        return false;
    }
    let text = join_words(&meaningful, false);
    if is_meta(&text) || is_credit_line(&text) {
        return false;
    }
    meaningful.iter().any(|w| {
        if has_label_prefix(&w.t) {
            return false;
        }
        han_count(&w.t) > 0 || {
            let run = w.t.chars().filter(|c| c.is_ascii_alphabetic()).count();
            run >= 2 && !is_chord(&w.t)
        }
    })
}

fn has_eq_prefix(text: &str) -> bool {
    let t = text.trim_start();
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 2 {
        return false;
    }
    t[digits..].starts_with('=') || t[digits..].starts_with('＝')
}

/// 找第一行歌词的下标（前面是谱头/标题区）。
pub fn row_start(infos: &[Row], image_width: f64) -> usize {
    let w_img = if image_width > 0.0 { image_width } else { 1.0 };
    let page_has_han = infos.iter().any(|r| {
        let ws: Vec<Word> = r
            .words
            .iter()
            .filter(|w| !is_noise_word(&w.t))
            .cloned()
            .collect();
        han_count(&join_words(&ws, false)) >= 4
    });
    let ok = |r: &Row| -> bool {
        if r.extent < w_img * 0.10 || !row_has_lyrics(&r.words) {
            return false;
        }
        let ws: Vec<Word> = r
            .words
            .iter()
            .filter(|w| !is_noise_word(&w.t))
            .cloned()
            .collect();
        let text = join_words(&ws, false);
        if is_credit_line(&text) {
            return false;
        }
        let han = han_count(&text);
        if page_has_han {
            if han < 4 {
                return false;
            }
            if ["【", "】", "[", "]"].iter().any(|k| text.contains(k))
                && split_label(&text).0.is_empty()
            {
                return false;
            }
            if text.trim_start().starts_with('=') || has_eq_prefix(&text) {
                return false;
            }
            if ["原调", "建议", "有多张", "转调", "可选"]
                .iter()
                .any(|k| text.contains(k))
                && han < 16
            {
                return false;
            }
            if text.contains('《') || text.contains('》') {
                return false;
            }
            if [
                "乐团",
                "乐队",
                "合唱团",
                "专辑",
                "词曲",
                "编曲",
                "制谱",
                "制作",
                "演唱",
                "原唱",
                "和声",
            ]
            .iter()
            .any(|k| text.contains(k))
            {
                return false;
            }
            if han < 5 && !text.chars().any(|c| "，。、！？；：,.．".contains(c)) {
                return false;
            }
            true
        } else {
            han == 0
                && text
                    .split(|c: char| !c.is_ascii_alphabetic())
                    .any(|w| w.len() >= 3)
        }
    };
    let cands: Vec<usize> = infos
        .iter()
        .enumerate()
        .filter(|(_, r)| ok(r))
        .map(|(i, _)| i)
        .collect();
    if cands.is_empty() {
        return 0;
    }
    // 真歌谱实测（Windows OCR）：标题行字号很大（73px），简谱行被误认成汉字后行高也很大（62–69px），
    // 歌词行只有约 43–45px。用候选行高的下四分位定基准，超过 1.35 倍的高行是标题/简谱，不算歌词正文。
    let mut hs: Vec<f64> = cands.iter().map(|&i| infos[i].max_h).collect();
    hs.sort_by(|a, b| a.total_cmp(b));
    let base_h = hs[hs.len() / 4].max(1.0);
    let mut filtered: Vec<usize> = cands
        .iter()
        .copied()
        .filter(|&i| infos[i].max_h <= base_h * 1.35)
        .collect();
    if filtered.is_empty() {
        filtered = cands;
    }
    // 第一行若是「大字号、无句读」的标题，且下一候选是更小字号或带句读的正文，则跳过它留给 title_guess。
    if filtered.len() >= 2 && filtered[0] == 0 {
        let r0 = &infos[filtered[0]];
        let r1 = &infos[filtered[1]];
        let text0 = join_words(
            &r0.words
                .iter()
                .filter(|w| !is_noise_word(&w.t))
                .cloned()
                .collect::<Vec<_>>(),
            false,
        );
        let p0 = text0.chars().any(|c| "，。、！？；：,.．!?;:".contains(c));
        let text1 = join_words(
            &r1.words
                .iter()
                .filter(|w| !is_noise_word(&w.t))
                .cloned()
                .collect::<Vec<_>>(),
            false,
        );
        let p1 = text1.chars().any(|c| "，。、！？；：,.．!?;:".contains(c));
        if !p0 && (r0.max_h >= r1.max_h * 1.08 || p1) {
            filtered.remove(0);
        }
    }
    filtered[0]
}

/// 曲谱标题常带调号尾巴：`奇异恩典（G调）` → `奇异恩典`。
pub fn title_base(name: &str) -> String {
    let t = clean_text(name);
    let cs: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len());
    let mut i = 0usize;
    while i < cs.len() {
        let c = cs[i];
        if c == '（' || c == '(' {
            if let Some(rel_end) = cs[i..].iter().position(|x| *x == '）' || *x == ')') {
                let seg: String = cs[i..i + rel_end].iter().collect();
                if seg.contains('调') {
                    i += rel_end + 1;
                    continue;
                }
            }
            out.push(c);
        } else {
            out.push(c);
        }
        i += 1;
    }
    let mut s = out.trim().to_string();
    for l in ['A', 'B', 'C', 'D', 'E', 'F', 'G'] {
        let pat = format!("{l}调");
        if s.ends_with(&pat) {
            s.truncate(s.len() - pat.len());
            s = s.trim().to_string();
        }
    }
    clean_text(&s)
}

/// 从歌词起始行之前的行里猜标题（字号 ≥ 行高 72% 的词；或英文标题行）。
pub fn title_guess(words: &[Word], image_width: f64) -> String {
    let infos = rows(words);
    let start = row_start(&infos, image_width);
    for r in infos.iter().take(start) {
        let has_latin = r.words.iter().any(|w| {
            w.t.split(|c: char| !c.is_ascii_alphabetic())
                .any(|p| p.len() >= 2)
        });
        let mut keep: Vec<Word> = r
            .words
            .iter()
            .filter(|w| {
                !is_meta(&clean_text(&w.t))
                    && (is_punct(&w.t) || has_latin || w.h >= r.max_h * 0.72)
            })
            .cloned()
            .collect();
        keep.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut text = join_words(&keep, !has_latin);
        if !split_label(&text).0.is_empty() {
            continue;
        }
        let count = text_count(&text);
        if !(2..=24).contains(&count) {
            continue;
        }
        if [
            "词曲",
            "作词",
            "作曲",
            "编曲",
            "演唱",
            "制谱",
            "歌谱",
            "公众号",
            "版权",
            "翻印",
        ]
        .iter()
        .any(|k| text.contains(k))
        {
            continue;
        }
        let low = text.to_lowercase();
        if [
            "words and music",
            "words by",
            "music by",
            "lyrics by",
            "arranged by",
            "composed by",
            "copyright",
        ]
        .iter()
        .any(|k| low.contains(k))
        {
            continue;
        }
        text = text
            .trim_start_matches(['《', '〈'])
            .trim_end_matches(['》', '〉'])
            .trim()
            .to_string();
        let base = title_base(&text);
        return if base.is_empty() { text } else { base };
    }
    String::new()
}

/// 行清洗：去页脚/版权/页码；逗号句号顿号分号换空格；保留其他标点；合并多余空格。
pub fn clean_line(s: &str, punct_to_space: bool) -> String {
    let mut t = clean_text(s);
    if t.is_empty() {
        return String::new();
    }
    if punct_to_space {
        let mut out = String::with_capacity(t.len());
        for c in t.chars() {
            if "，,。、；;.".contains(c) {
                out.push(' ');
            } else {
                out.push(c);
            }
        }
        t = out;
    }
    t = t
        .trim_matches(|c| "丨|｜，,。；;、:： ".contains(c))
        .to_string();
    let t = clean_text(&t);
    if t.is_empty() || is_credit_line(&t) || is_meta(&t) {
        return String::new();
    }
    t
}

fn looks_like_lyric(s: &str) -> bool {
    let text = clean_text(s);
    if text.is_empty() {
        return false;
    }
    if !split_label(&text).0.is_empty() {
        return true;
    }
    if is_credit_line(&text) || is_meta(&text) {
        return false;
    }
    let bare: String = text
        .chars()
        .filter(|c| is_cjk(*c) || c.is_ascii_alphanumeric())
        .collect();
    bare.chars().count() >= 2
}

/// OCR 词框 → 歌词行（逐行过滤噪声、去页脚、修复英文 Amen 等）。
pub fn words_to_lines(words: &[Word], image_width: f64, title: &str) -> Vec<String> {
    let _ = title;
    let infos = rows(words);
    let start = row_start(&infos, image_width);
    // 正文行高基准（下四分位）；明显更高的行是简谱音符/谱号被误认成汉字，整行丢弃。
    let mut body_hs: Vec<f64> = infos
        .iter()
        .skip(start)
        .filter(|r| r.han >= 2)
        .map(|r| r.max_h)
        .collect();
    body_hs.sort_by(|a, b| a.total_cmp(b));
    let body_cap = if body_hs.is_empty() {
        f64::INFINITY
    } else {
        body_hs[body_hs.len() / 4].max(1.0) * 1.35
    };
    let mut entries: Vec<String> = Vec::new();
    for r in infos.iter().skip(start) {
        if r.max_h > body_cap {
            continue;
        }
        let label = label_from_words(&r.words);
        let has_latin_word = r.words.iter().any(|w| {
            let wl =
                w.t.split(|c: char| !c.is_ascii_alphabetic())
                    .any(|p| p.len() >= 2);
            wl && !is_chord(&w.t)
        });
        if let Some((lab, rest)) = label {
            let extra: Vec<Word> = r
                .words
                .iter()
                .filter(|w| !is_noise_word(&w.t) && !is_chord(&w.t) && !is_bar_noise(&w.t))
                .cloned()
                .collect();
            let tail_text = join_words(&extra, !has_latin_word);
            let tail = if han_count(&tail_text) > 0 || has_latin_word {
                tail_text
            } else if han_count(&rest) > 0 {
                rest
            } else {
                String::new()
            };
            let line = clean_text(&format!("{lab} {tail}"));
            if !line.is_empty() {
                entries.push(line);
            }
            continue;
        }
        let mut keep: Vec<Word> = r
            .words
            .iter()
            .filter(|w| {
                let t = clean_text(&w.t);
                if t.is_empty() {
                    return false;
                }
                if t.chars().all(|c| c.is_ascii_digit()) {
                    return false;
                }
                if is_bar_noise(&t) {
                    return has_latin_word;
                }
                if is_rhythm(&t) || is_meta(&t) {
                    return false;
                }
                if is_chord(&t) && !(has_latin_word && t.eq_ignore_ascii_case("A")) {
                    return false;
                }
                if is_punct(&t) {
                    return true;
                }
                if w.h >= r.max_h * 0.68 {
                    return true;
                }
                if has_latin_word
                    && t.chars().any(|c| c.is_ascii_alphabetic())
                    && w.h >= r.max_h * 0.58
                {
                    return true;
                }
                false
            })
            .cloned()
            .collect();
        keep.sort_by(|a, b| a.x.total_cmp(&b.x));
        for w in keep.iter_mut() {
            if has_latin_word && is_bar_noise(&w.t) {
                w.t = "I".into();
            }
        }
        if keep.is_empty() || row_is_noise(&keep) {
            continue;
        }
        // 行内已有标点（，。！？）说明排版靠标点断句，不再按词间距补空格；否则中文会被拆成「你们 要 赞美」。
        let has_sep = keep.iter().any(|w| {
            clean_text(&w.t)
                .chars()
                .any(|c| "，,。.!?！？；;、：:".contains(c))
        });
        let text = join_words(&keep, !has_latin_word && !has_sep);
        let cleaned = clean_line(&repair_english(&text), true);
        if cleaned.is_empty() || !looks_like_lyric(&cleaned) {
            continue;
        }
        entries.push(cleaned);
    }
    merge_pickups(entries)
}

fn repair_english(s: &str) -> String {
    let mut t = clean_text(s);
    let low = t.to_lowercase();
    if low.starts_with("men ") || low.starts_with("men!") || low.starts_with("men！") {
        t = format!("A{}", &t[1..]);
    }
    t.replace("A-men", "Amen")
        .replace("A men", "Amen")
        .replace("Su-per-he-ro", "Super-hero")
}

fn merge_pickups(lines: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for cur in lines {
        if let Some(prev) = out.last().cloned() {
            let p = prev.trim_end();
            let prev_yes = p.to_lowercase().ends_with("yes");
            let low = cur.to_lowercase();
            let cur_amen = low.starts_with("amen") || low.starts_with("a·men");
            if prev_yes && cur_amen && p.len() > 3 {
                let stripped = p[..p.len() - 3].trim_end().to_string();
                if !stripped.is_empty() {
                    out.pop();
                    out.push(stripped);
                    out.push(format!("Yes {}", cur.trim_start()));
                    continue;
                }
            }
        }
        out.push(cur);
    }
    out
}

fn chunk_block(lines: &[String]) -> Vec<Vec<String>> {
    let mut pages = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let rem = lines.len() - i;
        let take = if rem <= 4 {
            rem
        } else if rem == 5 {
            3
        } else {
            4
        };
        pages.push(lines[i..i + take].to_vec());
        i += take;
    }
    pages
}

/// 把清洗后的行分成页：段落标签（主歌/副歌/桥段…）单独分段；每页 2–4 行（单行段除外）。
/// 段标签保留在该段第一页第一行（如「副歌」），方便校对框确认后按段写入。
pub fn paginate(lines: &[String]) -> Vec<Vec<String>> {
    let mut blocks: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for raw in lines {
        let line = clean_text(raw);
        if line.is_empty() {
            continue;
        }
        let (lab, rest_raw) = split_label(&line);
        if !lab.is_empty() {
            if !cur.is_empty() {
                blocks.push(std::mem::take(&mut cur));
            }
            cur.push(lab);
            let rest = clean_line(&rest_raw, true);
            if !rest.is_empty() {
                cur.push(rest);
            }
        } else {
            let l = clean_line(&line, true);
            if !l.is_empty() {
                cur.push(l);
            }
        }
    }
    if !cur.is_empty() {
        blocks.push(cur);
    }
    let mut pages = Vec::new();
    for b in blocks {
        pages.extend(chunk_block(&b));
    }
    pages
}

/// 完整流程：OCR 词框 → `{title, lines, pages}`（title/pages 为旧歌谱加歌契约）。
pub fn recognize_words(words: &[Word], image_width: f64) -> Value {
    let title = title_guess(words, image_width);
    let lines = words_to_lines(words, image_width, &title);
    let pages = paginate(&lines);
    json!({
        "title": title,
        "lines": lines,
        "pages": pages,
        "width": image_width,
        "wordCount": words.len(),
    })
}

/// 解析旧 `ocr_words.ps1` 输出的 JSON 文本。
pub fn parse_ocr_json(raw: &str) -> Result<OcrResult, String> {
    let raw = raw.trim_start_matches('\u{feff}');
    serde_json::from_str::<OcrResult>(raw).map_err(|e| format!("OCR 输出 JSON 解析失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str, x: f64, y: f64, wd: f64, h: f64) -> Word {
        Word {
            t: t.into(),
            x,
            y,
            w: wd,
            h,
        }
    }

    #[test]
    fn filters_chords_rhythm_meta_credit_and_labels() {
        for c in [
            "Am", "C/E", "F/G", "Bb", "G7", "Cmaj7", "Dmaj7", "Fdim7", "Asus4", "D/F#", "(D/E)",
            "N.C.", "G#m",
        ] {
            assert!(is_chord(c), "应识别为和弦: {c}");
        }
        for s in ["Every", "Amen", "奇异恩典", "Giant", "Will", "Fall"] {
            assert!(!is_chord(s), "不应识别为和弦: {s}");
        }
        for r in ["X", "x", "×", "|", "1/4", "4/4", "2"] {
            assert!(is_rhythm(r), "节奏: {r}");
        }
        assert!(!is_rhythm("哈利路亚"));
        for m in [
            "1=G",
            "G=1",
            "4/4",
            "♩=80",
            "♭B",
            "Chorus",
            "Verse2",
            "副歌",
            "主歌A",
            "To Chorus",
            "先F后Bb",
            "约3:16",
            "12",
            "第 3 页",
        ] {
            assert!(is_meta(m), "元信息: {m}");
        }
        assert!(!is_meta("奇异恩典何等甘甜"));
        for c in [
            "作词：小明",
            "词曲 张三",
            "赞美之泉 制谱",
            "火把音乐 专辑",
            "Words and Music by X",
            "Copyright 2020",
        ] {
            assert!(is_credit_line(c), "署名/版权: {c}");
        }
        assert!(!is_credit_line("奇异恩典何等甘甜"));
        assert!(
            is_noise_word("X")
                && is_noise_word("Am")
                && is_noise_word("1=G")
                && is_noise_word("，")
        );
        assert!(!is_noise_word("奇异恩典"));
        assert_eq!(
            split_label("副歌 前我失丧今被寻回"),
            ("副歌".into(), "前我失丧今被寻回".into())
        );
        assert_eq!(
            split_label("(Chorus) 哈利路亚"),
            ("副歌".into(), "哈利路亚".into())
        );
        assert_eq!(split_label("主歌1"), ("主歌".into(), String::new()));
        assert_eq!(split_label("奇异恩典"), (String::new(), "奇异恩典".into()));
        assert_eq!(title_base("奇异恩典（G调）"), "奇异恩典");
        assert_eq!(title_base("奇异恩典 G调"), "奇异恩典");
    }

    fn fixture_words() -> (Vec<Word>, f64) {
        let ws = vec![
            w("奇异恩典", 400.0, 40.0, 200.0, 48.0),
            w("1=G", 850.0, 115.0, 60.0, 24.0),
            w("4/4", 930.0, 115.0, 50.0, 24.0),
            w("1", 120.0, 150.0, 18.0, 28.0),
            w("2", 170.0, 150.0, 18.0, 28.0),
            w("3", 220.0, 150.0, 18.0, 28.0),
            w("Am", 120.0, 185.0, 46.0, 24.0),
            w("Em", 190.0, 185.0, 46.0, 24.0),
            w("C", 260.0, 185.0, 24.0, 24.0),
            w("G7", 300.0, 185.0, 36.0, 24.0),
            w("奇异恩典", 140.0, 230.0, 200.0, 42.0),
            w("何等甘甜", 380.0, 230.0, 200.0, 42.0),
            w("我罪已得赦免", 140.0, 292.0, 420.0, 42.0),
            w("副歌", 140.0, 356.0, 90.0, 40.0),
            w("前我失丧今被寻回", 140.0, 420.0, 560.0, 42.0),
            w("瞎眼今得看见", 140.0, 482.0, 380.0, 42.0),
            w("赞美之泉", 380.0, 900.0, 120.0, 22.0),
            w("制谱", 520.0, 900.0, 60.0, 22.0),
        ];
        (ws, 1000.0)
    }

    #[test]
    fn synthetic_score_title_lines_filters_and_pages() {
        let (ws, width) = fixture_words();
        let r = recognize_words(&ws, width);
        assert_eq!(r["title"], "奇异恩典", "{r}");
        let lines: Vec<String> = r["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert!(lines.iter().any(|l| l == "奇异恩典 何等甘甜"), "{lines:?}");
        assert!(lines.iter().any(|l| l == "我罪已得赦免"), "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("前我失丧今被寻回")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|l| l == "瞎眼今得看见"), "{lines:?}");
        for bad in ["Am", "Em", "G7", "1=G", "4/4", "制谱", "赞美之泉"] {
            assert!(
                !lines.iter().any(|l| l.contains(bad)),
                "噪声 {bad} 漏进歌词: {lines:?}"
            );
        }
        let pages = r["pages"].as_array().unwrap();
        assert!(!pages.is_empty());
        let chorus_page = pages
            .iter()
            .find(|p| p.as_array().unwrap().iter().any(|x| x == "副歌"))
            .expect("应有副歌页");
        let cl = chorus_page.as_array().unwrap();
        assert_eq!(cl[0], "副歌");
        assert!(cl.iter().any(|x| x == "前我失丧今被寻回"));
        let verse_page = pages
            .iter()
            .find(|p| p.as_array().unwrap().iter().any(|x| x == "我罪已得赦免"))
            .unwrap();
        assert!(!verse_page.as_array().unwrap().iter().any(|x| x == "副歌"));
        for p in pages {
            let n = p.as_array().unwrap().len();
            assert!((1..=4).contains(&n), "每页 1–4 行: {p}");
        }
    }

    #[test]
    fn paginate_commas_to_space_and_keep_other_punct_and_2_to_4_lines() {
        let lines: Vec<String> = vec![
            "奇异恩典，何等甘甜。".into(),
            "我罪已得赦免！".into(),
            "前我失丧、今被寻回？".into(),
            "瞎眼今得看见：阿们".into(),
            "主歌二 第一句".into(),
            "第二句".into(),
        ];
        let pages = paginate(&lines);
        assert_eq!(pages.len(), 2, "{pages:?}");
        assert_eq!(
            pages[0],
            vec![
                "奇异恩典 何等甘甜",
                "我罪已得赦免！",
                "前我失丧 今被寻回？",
                "瞎眼今得看见：阿们"
            ]
        );
        // 「主歌二 第一句」：数字后缀归标签（主歌），余下当歌词；段界另起一页
        assert_eq!(pages[1], vec!["主歌", "第一句", "第二句"]);
        let five: Vec<String> = (1..=5).map(|i| format!("第{i}行歌词")).collect();
        let p5 = paginate(&five);
        let sizes: Vec<usize> = p5.iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![3, 2]);
    }

    #[test]
    fn tall_title_and_notation_rows_from_real_score_are_filtered() {
        // 对应真歌谱（1280×1798，Windows OCR）：标题 73px、简谱误识字 63px、歌词 43px。
        let ws = vec![
            w("你们", 312.0, 80.0, 145.0, 69.0),
            w("要", 470.0, 81.0, 69.0, 67.0),
            w("赞美", 548.0, 80.0, 146.0, 69.0),
            w("耶和", 704.0, 81.0, 146.0, 69.0),
            w("华", 860.0, 80.0, 69.0, 70.0),
            w("510", 56.0, 86.0, 93.0, 52.0),
            // 简谱行：误认成“旦亘卫”等，字号 63
            w("旦", 73.0, 493.0, 25.0, 44.0),
            w("亘", 106.0, 493.0, 40.0, 44.0),
            w("旦", 224.0, 493.0, 27.0, 44.0),
            w("旦", 276.0, 493.0, 25.0, 45.0),
            w("卫", 314.0, 493.0, 39.0, 44.0),
            w("旦", 377.0, 493.0, 27.0, 45.0),
            w("目", 456.0, 482.0, 20.0, 62.0),
            w("到", 699.0, 481.0, 39.0, 63.0),
            w("亘", 796.0, 493.0, 35.0, 45.0),
            // 歌词 43px，带标点
            w("你们", 64.0, 374.0, 104.0, 42.0),
            w("要", 206.0, 376.0, 41.0, 40.0),
            w("赞美", 293.0, 375.0, 86.0, 42.0),
            w("耶和华", 395.0, 376.0, 94.0, 42.0),
            w("！", 541.0, 378.0, 9.0, 34.0),
            w("在上帝的圣所赞美", 592.0, 375.0, 290.0, 42.0),
            w("他", 1048.0, 374.0, 43.0, 42.0),
            w(
                "在他显能力的穹苍赞美他。要因他大能的作为",
                64.0,
                560.0,
                1090.0,
                43.0,
            ),
        ];
        let r = recognize_words(&ws, 1280.0);
        assert_eq!(r["title"], "你们要赞美耶和华", "{r}");
        let lines: Vec<String> = r["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(
            lines[0], "你们要赞美耶和华！在上帝的圣所赞美他",
            "{lines:?}"
        );
        assert!(lines[1].starts_with("在他显能力的穹苍赞美他"), "{lines:?}");
        assert!(
            !lines
                .iter()
                .any(|l| l.contains("旦") || l.contains("亘") || l.contains("510")),
            "简谱/页码漏进歌词: {lines:?}"
        );
    }

    #[test]
    fn parse_old_ps1_json_contract() {
        let raw = r#"{"image":"x.png","width":1000,"height":600,"words":[{"t":"奇异恩典","x":400,"y":40,"w":200,"h":48}]}"#;
        let r = parse_ocr_json(raw).unwrap();
        assert_eq!(r.width, 1000.0);
        assert_eq!(r.words.len(), 1);
        assert_eq!(r.words[0].t, "奇异恩典");
        assert!(parse_ocr_json("not json").is_err());
    }
}
