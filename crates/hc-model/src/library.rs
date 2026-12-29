//! 歌库 / 经文库 / 样式索引 / 本地媒体记录（docs/02 §5、§8）。

use crate::style::Style;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SongSection {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Song {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub sections: Vec<SongSection>,
    #[serde(default)]
    pub tags: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BibleBook {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub abb: String,
    #[serde(default)]
    pub chapters: u32,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Bible {
    #[serde(default)]
    pub version: Value,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub books: Vec<BibleBook>,
    /// 键为 `"<书id>-<章>"`，值为 `[[节号, 经文], …]`。
    #[serde(default)]
    pub verses: BTreeMap<String, Vec<(i64, String)>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SongStyleEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tpl: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<Style>,
    #[serde(
        default,
        rename = "titleStyle",
        skip_serializing_if = "Option::is_none"
    )]
    pub title_style: Option<Style>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

pub type SongStyleMap = BTreeMap<String, SongStyleEntry>;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LocalMediaItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocalMedia {
    #[serde(default = "default_version")]
    pub version: i64,
    #[serde(default)]
    pub music: Vec<LocalMediaItem>,
    #[serde(default)]
    pub video: Vec<LocalMediaItem>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_version() -> i64 {
    1
}

impl Default for LocalMedia {
    fn default() -> Self {
        LocalMedia {
            version: 1,
            music: Vec::new(),
            video: Vec::new(),
            extra: Map::new(),
        }
    }
}

/// 素材库文件（`materials.json`）：结构整体原样保留（docs/02 §7）。
pub type MaterialFile = Map<String, Value>;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/old-data")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn songs_roundtrip_354() {
        let raw = fixture("songs.json");
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let songs: Vec<Song> = serde_json::from_slice(&raw).unwrap();
        assert_eq!(songs.len(), 354);
        assert!(songs.iter().any(|s| s.name == "爱的誓言"));
        assert_eq!(serde_json::to_value(&songs).unwrap(), orig);
    }

    #[test]
    fn bible_roundtrip_66_books_1189_chapters() {
        let raw = fixture("bible.json");
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let bible: Bible = serde_json::from_slice(&raw).unwrap();
        assert_eq!(bible.books.len(), 66);
        assert_eq!(bible.verses.len(), 1189);
        assert_eq!(bible.verses["1-1"][0].0, 1);
        assert!(bible.verses["1-1"][0].1.starts_with("起初"));
        assert_eq!(serde_json::to_value(&bible).unwrap(), orig);
    }

    #[test]
    fn local_media_roundtrip() {
        let raw = fixture("local-media.json");
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let lm: LocalMedia = serde_json::from_slice(&raw).unwrap();
        assert!(!lm.music.is_empty());
        assert_eq!(serde_json::to_value(&lm).unwrap(), orig);
    }

    #[test]
    fn songstyle_roundtrip() {
        let raw = fixture("songstyle.json");
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let m: SongStyleMap = serde_json::from_slice(&raw).unwrap();
        assert!(m.contains_key("定睛在耶稣身上"));
        assert_eq!(serde_json::to_value(&m).unwrap(), orig);
    }
}
