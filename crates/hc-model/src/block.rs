//! 自由排版块 `Block` 与逐字 run `TextRun`（docs/02 §2.5）。
//!
//! `Block` 用 map 承载（保留旧字段原样，包括 `shadow:"false"` 这类怪值），
//! 读取用带默认值的访问器。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Block {
    pub fields: Map<String, Value>,
}

impl Block {
    pub fn from_value(v: Value) -> Option<Block> {
        match v {
            Value::Object(fields) => Some(Block { fields }),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }

    pub fn kind(&self) -> &str {
        self.fields
            .get("type")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(if self.fields.contains_key("src") {
                "img"
            } else {
                "text"
            })
    }

    pub fn is_img(&self) -> bool {
        self.kind() == "img"
    }

    pub fn role(&self) -> &str {
        self.fields
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    fn num(&self, key: &str) -> f32 {
        self.fields
            .get(key)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or(0.0)
    }

    pub fn x(&self) -> f32 {
        self.num("x")
    }
    pub fn y(&self) -> f32 {
        self.num("y")
    }
    pub fn w(&self) -> f32 {
        self.num("w")
    }
    pub fn h(&self) -> f32 {
        self.num("h")
    }
    pub fn fs(&self) -> f32 {
        self.fields
            .get("fs")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or(4.0)
    }
    pub fn lh(&self) -> f32 {
        self.fields
            .get("lh")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or(1.25)
    }
    pub fn text(&self) -> &str {
        self.fields
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
    }
    pub fn src(&self) -> &str {
        self.fields.get("src").and_then(Value::as_str).unwrap_or("")
    }
    pub fn color(&self) -> &str {
        self.fields
            .get("color")
            .and_then(Value::as_str)
            .unwrap_or("#ffffff")
    }
    pub fn font(&self) -> &str {
        self.fields
            .get("font")
            .and_then(Value::as_str)
            .unwrap_or("Microsoft YaHei")
    }
    pub fn align(&self) -> &str {
        self.fields
            .get("align")
            .and_then(Value::as_str)
            .unwrap_or("center")
    }
    /// 6.3 垂直对齐：`"middle"` + 有 `h` 时块内垂直居中；空/`top` = 顶对齐。
    pub fn valign(&self) -> &str {
        self.fields
            .get("valign")
            .and_then(Value::as_str)
            .unwrap_or("")
    }
    /// 旧数据里 `shadow` 可能是数字、bool 或字符串 `"false"`。
    pub fn bold(&self) -> bool {
        truthy(self.fields.get("bold"))
    }
    pub fn shadow_on(&self) -> bool {
        truthy(self.fields.get("shadow"))
    }

    pub fn runs(&self) -> Vec<TextRun> {
        match self.fields.get("runs") {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| serde_json::from_value::<TextRun>(v.clone()).ok())
                .collect(),
            _ => Vec::new(),
        }
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|x| x != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !matches!(s.as_str(), "" | "false" | "0" | "off" | "none"),
        _ => false,
    }
}

/// 逐字样式 run（只读视图；字段以旧数据实际出现的为准，未知字段进 extra）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TextRun {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// 逐字补丁（P7-8 工具条）：只对选中的字符区间生效；`fs_delta` 是相对「当前有效字号」的增减（A−/A＋）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunPatch {
    pub fs_delta: f32,
    pub color: Option<String>,
    pub bold: Option<bool>,
}

/// 单个字符的 run 覆盖样式（None = 用块自己的样式）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunStyle {
    pub fs: Option<f32>,
    pub color: Option<String>,
    pub bold: Option<bool>,
    pub font: Option<String>,
}

impl RunStyle {
    pub fn is_plain(&self) -> bool {
        self.fs.is_none() && self.color.is_none() && self.bold.is_none() && self.font.is_none()
    }
}

/// 把 `runs` 按顺序铺到 `chars` 上（runs 与 text 对不齐时多出的部分忽略）。
fn expand_styles(chars: &[char], runs: &[TextRun]) -> Vec<RunStyle> {
    let mut styles = vec![RunStyle::default(); chars.len()];
    let mut idx = 0usize;
    'outer: for run in runs {
        for _ in run.text.chars() {
            if idx >= chars.len() {
                break 'outer;
            }
            styles[idx] = RunStyle {
                fs: run.fs,
                color: run.color.clone(),
                bold: run.bold,
                font: run.font.clone(),
            };
            idx += 1;
        }
    }
    styles
}

/// 逐字符样式 → runs：覆盖整段文字（中间无样式的段也要留 `{text}` 占位，否则后面 run 的 utf16 偏移会错位），
/// 相邻同样式合并；全为默认 → 空 vec（表示没有任何逐字样式）。
fn compress_runs(chars: &[char], styles: &[RunStyle]) -> Vec<TextRun> {
    if chars.is_empty() || styles.iter().all(RunStyle::is_plain) {
        return Vec::new();
    }
    let mut out: Vec<TextRun> = Vec::new();
    let mut cur: Option<RunStyle> = None;
    let mut buf = String::new();
    for (ch, st) in chars.iter().zip(styles.iter()) {
        if cur.as_ref() != Some(st) {
            if let Some(s) = cur.take() {
                out.push(TextRun {
                    text: std::mem::take(&mut buf),
                    fs: s.fs,
                    color: s.color,
                    bold: s.bold,
                    font: s.font,
                    extra: Map::new(),
                });
            }
            cur = Some(st.clone());
        }
        buf.push(*ch);
    }
    if let Some(s) = cur {
        if !buf.is_empty() {
            out.push(TextRun {
                text: buf,
                fs: s.fs,
                color: s.color,
                bold: s.bold,
                font: s.font,
                extra: Map::new(),
            });
        }
    }
    out
}

/// 对字符区间 `[start, end)` 应用逐字补丁 → 新 runs（全段覆盖、相邻同样式合并、无样式→空）。
pub fn apply_run_patch(
    runs: &[TextRun],
    text: &str,
    block_fs: f32,
    start: usize,
    end: usize,
    patch: &RunPatch,
) -> Vec<TextRun> {
    let chars: Vec<char> = text.chars().collect();
    let mut styles = expand_styles(&chars, runs);
    let start = start.min(chars.len());
    let end = end.min(chars.len()).max(start);
    for st in &mut styles[start..end] {
        if patch.fs_delta != 0.0 {
            let cur = st.fs.unwrap_or(block_fs) + patch.fs_delta;
            st.fs = Some(((cur.clamp(1.0, 40.0)) * 100.0).round() / 100.0);
        }
        if let Some(c) = &patch.color {
            st.color = Some(c.clone());
        }
        if let Some(b) = patch.bold {
            st.bold = Some(b);
        }
    }
    compress_runs(&chars, &styles)
}

/// 整段块级补丁（color/bold/fs）后，清掉逐字 runs 里被覆盖的同名字段（保留其他逐字覆盖）；
/// 返回新 runs（全平 → 空 vec）。runs 与 text 对不齐时按 text 长度补齐。
pub fn clear_run_override(
    runs: &[TextRun],
    text: &str,
    clear_color: bool,
    clear_bold: bool,
    clear_fs: bool,
) -> Vec<TextRun> {
    let chars: Vec<char> = text.chars().collect();
    let mut styles = expand_styles(&chars, runs);
    for st in &mut styles {
        if clear_color {
            st.color = None;
        }
        if clear_bold {
            st.bold = None;
        }
        if clear_fs {
            st.fs = None;
        }
    }
    compress_runs(&chars, &styles)
}

/// 在字符位置 `at` 插入文字：新字继承插入点前一个字符（开头则第一个字符）的 run 样式 → (新 text, 新 runs)。
pub fn runs_insert(
    runs: &[TextRun],
    text: &str,
    at: usize,
    insert: &str,
) -> (String, Vec<TextRun>) {
    let mut chars: Vec<char> = text.chars().collect();
    let mut styles = expand_styles(&chars, runs);
    let at = at.min(chars.len());
    // 新字继承插入点前一个字符的样式（在开头则继承第一个字符）——在带样式的字后面接着打字风格一致
    let inherit = if at > 0 {
        styles[at - 1].clone()
    } else {
        styles.first().cloned().unwrap_or_default()
    };
    let ins: Vec<char> = insert.chars().collect();
    let ins_styles = vec![inherit; ins.len()];
    chars.splice(at..at, ins.iter().copied());
    styles.splice(at..at, ins_styles);
    let new_text: String = chars.iter().collect();
    (new_text, compress_runs(&chars, &styles))
}

/// 删除字符区间 `[start, end)` → (新 text, 新 runs)。
pub fn runs_delete(
    runs: &[TextRun],
    text: &str,
    start: usize,
    end: usize,
) -> (String, Vec<TextRun>) {
    let chars: Vec<char> = text.chars().collect();
    let mut styles = expand_styles(&chars, runs);
    let start = start.min(chars.len());
    let end = end.min(chars.len()).max(start);
    let mut new_chars = chars;
    new_chars.drain(start..end);
    styles.drain(start..end);
    let new_text: String = new_chars.iter().collect();
    (new_text, compress_runs(&new_chars, &styles))
}

/// 某字符位置的 run 覆盖样式（工具条显示选区当前样式用；越界 → None）。
pub fn run_style_at(runs: &[TextRun], text: &str, at: usize) -> Option<RunStyle> {
    let chars: Vec<char> = text.chars().collect();
    if at >= chars.len() {
        return None;
    }
    expand_styles(&chars, runs).into_iter().nth(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_accessors_and_odd_shadow() {
        let b = Block::from_value(serde_json::json!({
            "type":"text","role":"title","x":0,"y":1.81,"w":100,"fs":6.05,"color":"#ffffff",
            "font":"Microsoft YaHei","align":"center","lh":1.4,"bold":true,"shadow":"false","text":"一件礼物"
        }))
        .unwrap();
        assert_eq!(b.kind(), "text");
        assert_eq!(b.role(), "title");
        assert!((b.y() - 1.81).abs() < 1e-6);
        assert_eq!(b.fs(), 6.05);
        assert!(b.bold());
        assert!(!b.shadow_on());
        assert_eq!(b.text(), "一件礼物");
        // 原样写回
        let orig: Value =
            serde_json::from_str(r#"{"type":"text","shadow":"false","x":0}"#).unwrap();
        let blk = Block::from_value(orig.clone()).unwrap();
        assert_eq!(serde_json::to_value(&blk).unwrap(), orig);
    }

    #[test]
    fn img_block_defaults_empty_kind_to_img() {
        let b = Block::from_value(
            serde_json::json!({"src":"pasted/a.png","x":0,"y":0,"w":100,"h":100}),
        )
        .unwrap();
        assert!(b.is_img());
        assert_eq!(b.src(), "pasted/a.png");
    }

    fn runs_text(runs: &[TextRun]) -> String {
        runs.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn apply_run_patch_on_selection_splits_and_merges() {
        // 10 个字的文本，选 [2,5)：颜色红、粗体
        let text = "一二三四五六七八九十";
        let patch = RunPatch {
            fs_delta: 0.0,
            color: Some("#ff0000".into()),
            bold: Some(true),
        };
        let runs = apply_run_patch(&[], text, 6.0, 2, 5, &patch);
        assert_eq!(runs_text(&runs), text, "runs 必须拼出整段文字");
        // 五段：[0,2) 无样式 / [2,5) 红粗 / [5,10) 无样式
        assert_eq!(runs.len(), 3);
        assert!(runs[0].fs.is_none() && runs[0].color.is_none() && runs[0].bold.is_none());
        assert_eq!(runs[1].text, "三四五");
        assert_eq!(runs[1].color.as_deref(), Some("#ff0000"));
        assert_eq!(runs[1].bold, Some(true));
        assert_eq!(runs[2].text, "六七八九十");
        // 再对 [3,4) 改字号 +1：与已有红粗叠加，拆成 5 段
        let runs2 = apply_run_patch(
            &runs,
            text,
            6.0,
            3,
            4,
            &RunPatch {
                fs_delta: 1.0,
                ..Default::default()
            },
        );
        assert_eq!(runs_text(&runs2), text);
        let st3 = run_style_at(&runs2, text, 3).unwrap();
        assert_eq!(st3.fs, Some(7.0));
        assert_eq!(st3.color.as_deref(), Some("#ff0000"));
        let st4 = run_style_at(&runs2, text, 4).unwrap();
        assert_eq!(st4.fs, None);
        assert_eq!(st4.color.as_deref(), Some("#ff0000"));
        // 对同一段再 A− 取消不了？直接改回：整段 [2,5) 字色白 → 与 plain 段只差 bold
        let runs3 = apply_run_patch(
            &runs2,
            text,
            6.0,
            2,
            5,
            &RunPatch {
                color: Some("#ffffff".into()),
                ..Default::default()
            },
        );
        assert_eq!(runs_text(&runs3), text);
        // 清零 fs：模拟把整个选区 fs 减回（用 delta 反向）→ 全 plain 时 runs 应为空
        let plain = apply_run_patch(
            &[],
            text,
            6.0,
            0,
            text.chars().count(),
            &RunPatch::default(),
        );
        assert!(plain.is_empty(), "空补丁不动 → 仍无 runs");
    }

    #[test]
    fn runs_insert_and_delete_keep_styles_and_text() {
        let text = "主爱世人";
        let runs = apply_run_patch(
            &[],
            text,
            6.0,
            0,
            2,
            &RunPatch {
                fs_delta: 2.0,
                ..Default::default()
            },
        );
        assert_eq!(runs_text(&runs), text);
        // 在「主爱」后插入「真」：继承前一个字（爱）的字号 8
        let (t2, r2) = runs_insert(&runs, text, 2, "真");
        assert_eq!(t2, "主爱真世人");
        assert_eq!(runs_text(&r2), t2);
        assert_eq!(run_style_at(&r2, &t2, 2).unwrap().fs, Some(8.0));
        assert_eq!(run_style_at(&r2, &t2, 3).unwrap().fs, None);
        // 删除「爱真」→ 「主世人」，前半仍 8
        let (t3, r3) = runs_delete(&r2, &t2, 1, 3);
        assert_eq!(t3, "主世人");
        assert_eq!(runs_text(&r3), t3);
        assert_eq!(run_style_at(&r3, &t3, 0).unwrap().fs, Some(8.0));
        assert_eq!(run_style_at(&r3, &t3, 1).unwrap().fs, None);
        // 插入换行不影响
        let (t4, _) = runs_insert(&[], "甲乙", 1, "\n");
        assert_eq!(t4, "甲\n乙");
        // 越界位置不 panic
        let (t5, _) = runs_insert(&[], "甲", 99, "乙");
        assert_eq!(t5, "甲乙");
    }
}
