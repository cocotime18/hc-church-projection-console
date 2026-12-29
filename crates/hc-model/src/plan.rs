//! `Plan` 节目单与 `PlanItem`（map 承载保留旧字段，docs/02 §2）。

use crate::page::{build_pages, V2Page};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    Poem,
    Text,
    Bible,
    Countdown,
    Audio,
    Video,
    Other(String),
}

impl ItemKind {
    pub fn parse(s: &str) -> ItemKind {
        match s {
            "poem" => ItemKind::Poem,
            "text" => ItemKind::Text,
            "bible" => ItemKind::Bible,
            "countdown" => ItemKind::Countdown,
            "audio" => ItemKind::Audio,
            "video" => ItemKind::Video,
            other => ItemKind::Other(other.to_string()),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            ItemKind::Poem => "poem",
            ItemKind::Text => "text",
            ItemKind::Bible => "bible",
            ItemKind::Countdown => "countdown",
            ItemKind::Audio => "audio",
            ItemKind::Video => "video",
            ItemKind::Other(s) => s,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Plan {
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub version: Value,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub updated: Value,
    #[serde(default)]
    pub items: Vec<PlanItem>,
    #[serde(default, rename = "musicList", skip_serializing_if = "Option::is_none")]
    pub music_list: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub from: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Plan {
    pub fn load_bytes(bytes: &[u8]) -> Result<Plan, serde_json::Error> {
        serde_json::from_slice(bytes)
    }
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
    pub fn item(&self, i: usize) -> Option<&PlanItem> {
        self.items.get(i)
    }
    pub fn item_mut(&mut self, i: usize) -> Option<&mut PlanItem> {
        self.items.get_mut(i)
    }
    pub fn item_count(&self) -> usize {
        self.items.len()
    }
    /// 背景音乐列表（缺省为空）。
    pub fn music_list(&self) -> &[Value] {
        self.music_list.as_deref().unwrap_or(&[])
    }
    /// 取可变背景音乐列表（缺则创建）。
    pub fn music_list_mut(&mut self) -> &mut Vec<Value> {
        self.music_list.get_or_insert_with(Vec::new)
    }
}

/// 节目项：字段原样装在 map 里（旧数据 40+ 字段、未知字段全保留）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct PlanItem {
    pub fields: Map<String, Value>,
}

impl PlanItem {
    pub fn new(kind: ItemKind, name: &str) -> PlanItem {
        let mut fields = Map::new();
        fields.insert("type".into(), Value::String(kind.as_str().into()));
        fields.insert("name".into(), Value::String(name.into()));
        PlanItem { fields }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.fields.get_mut(key)
    }
    pub fn set(&mut self, key: &str, v: impl Into<Value>) {
        self.fields.insert(key.into(), v.into());
    }
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.fields.remove(key)
    }
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }
    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.fields.get(key).and_then(Value::as_f64)
    }
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.fields.get(key).and_then(Value::as_bool)
    }
    pub fn get_array(&self, key: &str) -> Option<&Vec<Value>> {
        self.fields.get(key).and_then(Value::as_array)
    }

    pub fn kind(&self) -> ItemKind {
        ItemKind::parse(self.get_str("type").unwrap_or(""))
    }
    pub fn name(&self) -> &str {
        self.get_str("name").unwrap_or("")
    }
    /// 旧版文本项自动识别（`isSongText`）：带非空 `poemSections` 直接算；
    /// 否则首行=歌名、至少 4 行、平均行长 ≤ 32 个字 → 按歌词处理。
    pub fn is_song_text(&self) -> bool {
        if self.kind() != ItemKind::Text {
            return false;
        }
        if self
            .get_array("poemSections")
            .is_some_and(|a| a.iter().any(|s| s.get("lines").is_some()))
        {
            return true;
        }
        let title = self.name().trim().to_string();
        if title.is_empty() {
            return false;
        }
        let lines: Vec<String> = self
            .get_array("lines")
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if lines.len() < 4 {
            return false;
        }
        let first = lines[0].replace('\n', " ");
        let first = first.trim();
        if first.is_empty() {
            return false;
        }
        // 歌名被改长后（例如歌曲页名「一同齐声宣扬」，首行歌名仍是「一同齐声」）也要认得出是歌曲：
        // 首行是歌名开头（按去空白后的字数 ≥2 计）也算对上；只放宽这一方向，避免长公告首行被误判。
        let first_norm: String = first.split_whitespace().collect();
        let title_norm: String = title.split_whitespace().collect();
        let first_ok = first == title
            || (first_norm.chars().count() >= 2 && title_norm.starts_with(&first_norm));
        if !first_ok {
            return false;
        }
        let total: usize = lines
            .iter()
            .map(|s| s.replace('\n', "").chars().count())
            .sum();
        (total as f32 / lines.len() as f32) <= 32.0
    }

    pub fn is_song_like(&self) -> bool {
        matches!(self.kind(), ItemKind::Poem)
            || self.get_bool("songLike").unwrap_or(false)
            || self.is_song_text()
    }
    pub fn sections(&self) -> Vec<Section> {
        self.get_array("sections")
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| serde_json::from_value(v.clone()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn verses(&self) -> Vec<Verse> {
        self.get_array("verses")
            .map(|arr| {
                arr.iter()
                    .map(|v| Verse {
                        fields: v.as_object().cloned().unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn tpl(&self) -> Option<&str> {
        self.get_str("tpl").filter(|s| !s.is_empty())
    }
    pub fn page_count(&self) -> usize {
        build_pages(self).len()
    }
    pub fn page_at(&self, i: usize) -> Option<V2Page> {
        build_pages(self).into_iter().nth(i)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Section {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub no: i64,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Section {
    fn default() -> Self {
        Section {
            label: String::new(),
            no: 0,
            lines: Vec::new(),
            extra: Map::new(),
        }
    }
}

/// 经文节（字段名以旧数据为准，map 承载）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct Verse {
    pub fields: Map<String, Value>,
}

impl Verse {
    pub fn v(&self) -> i64 {
        self.fields.get("v").and_then(Value::as_i64).unwrap_or(0)
    }
    pub fn t(&self) -> &str {
        self.fields.get("t").and_then(Value::as_str).unwrap_or("")
    }
    pub fn no(&self) -> i64 {
        self.fields.get("no").and_then(Value::as_i64).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/old-data")
            .join(name)
    }

    #[test]
    fn old_plan_semantic_roundtrip() {
        let raw = std::fs::read(fixture("plan.json")).unwrap();
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let plan = Plan::load_bytes(&raw).unwrap();
        assert_eq!(plan.items.len(), 19);
        let back: Value = serde_json::to_value(&plan).unwrap();
        assert_eq!(back, orig, "旧 plan.json 往返必须语义相等");
    }

    #[test]
    fn page_counts_match_old_v2pages() {
        let raw = std::fs::read(fixture("plan.json")).unwrap();
        let plan = Plan::load_bytes(&raw).unwrap();
        for (i, item) in plan.items.iter().enumerate() {
            let v2 = item.get_array("v2Pages").map(|a| a.len()).unwrap_or(0);
            assert_eq!(item.page_count(), v2, "item {i} ({}) 页数", item.name());
        }
    }

    #[test]
    fn song_text_accepts_title_extended_from_first_line() {
        // 2026-12-28：旧场次「一同齐声宣扬」首行歌名是「一同齐声」，歌名改长后仍要判成歌曲文本；
        // 同时普通长文本不能被放宽的规则误判。
        let song: PlanItem = serde_json::from_value(serde_json::json!({
            "type": "text",
            "name": "一同齐声宣扬",
            "lines": [
                "一同齐声",
                "耶稣降生 普天同庆\n两千年前 为你为我",
                "小小君王 在马槽里\n天使天军 报好消息",
                "让我们一同齐声宣扬\n传报大好的消息"
            ]
        }))
        .unwrap();
        assert!(song.is_song_text(), "歌名以首行开头应判为歌曲文本");
        let plain: PlanItem = serde_json::from_value(serde_json::json!({
            "type": "text",
            "name": "家事",
            "lines": ["关心神家里的事", "家事", "1、每天早上6:00-7:00在教会祷告室二楼都有晨祷", "2、下周服侍人员安排"]
        }))
        .unwrap();
        assert!(!plain.is_song_text(), "普通文本不应误判");
        // 首行比歌名长（祷告 开头但不是歌名）不算对上
        let prayer: PlanItem = serde_json::from_value(serde_json::json!({
            "type": "text",
            "name": "祷告",
            "lines": ["祷 告 把 一 切 交 托 给 神", "二", "三", "四"]
        }))
        .unwrap();
        assert!(!prayer.is_song_text(), "首行更长不算歌名");
    }

    #[test]
    fn poem_cover_and_lyric_section_ids() {
        let raw = std::fs::read(fixture("plan.json")).unwrap();
        let plan = Plan::load_bytes(&raw).unwrap();
        let poem = plan
            .items
            .iter()
            .find(|it| it.kind() == ItemKind::Poem)
            .unwrap();
        let pages = build_pages(poem);
        assert_eq!(pages[0].role, crate::page::PageRole::Cover);
        assert_eq!(pages[1].role, crate::page::PageRole::Lyric);
        assert_eq!(pages[1].section_id.as_deref(), Some("sec_1"));
        assert_eq!(pages.len(), 1 + poem.sections().len());
    }
}
