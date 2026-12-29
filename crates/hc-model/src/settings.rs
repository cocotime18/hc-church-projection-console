//! `Settings`（docs/02 §4）。数字字段用 `serde_json::Number` 保留旧 JSON 原样。

use crate::style::DEFAULT_FONT;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;

fn default_scale() -> Number {
    Number::from_f64(1.0).unwrap_or_else(|| Number::from(0))
}
fn default_font() -> String {
    DEFAULT_FONT.into()
}
fn default_duck() -> u8 {
    70
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    #[serde(default = "default_scale")]
    pub scale: Number,
    #[serde(default = "default_font")]
    pub font: String,
    #[serde(default, rename = "defaultTpl")]
    pub default_tpl: BTreeMap<String, String>,
    #[serde(default = "default_duck", rename = "duckLevel")]
    pub duck_level: u8,
    #[serde(default, rename = "bgSound")]
    pub bg_sound: BTreeMap<String, bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            scale: default_scale(),
            font: default_font(),
            default_tpl: BTreeMap::new(),
            duck_level: default_duck(),
            bg_sound: BTreeMap::new(),
            extra: Map::new(),
        }
    }
}

impl Settings {
    pub fn scale_f32(&self) -> f32 {
        self.scale.as_f64().unwrap_or(1.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_roundtrip() {
        let raw = std::fs::read(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/old-data/settings.json"),
        )
        .unwrap();
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let s: Settings = serde_json::from_slice(&raw).unwrap();
        assert_eq!(s.duck_level, 70);
        assert_eq!(s.scale_f32(), 1.6);
        assert_eq!(s.default_tpl.get("song").map(String::as_str), Some("999"));
        assert_eq!(serde_json::to_value(&s).unwrap(), orig);
    }
}
