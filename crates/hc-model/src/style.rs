//! `Style`（正文 / 标题样式，docs/02 §2.3）。
//!
//! 字段全用 `Option` + `skip_serializing_if`：旧数据缺的字段写回仍缺，未知字段进 `extra`；
//! 数字用 `serde_json::Number` 存储以保留旧 JSON 原样（整数不变成 `85.0`、`1.6` 不走样）；
//! 取值用 `*_or()` 拿有效默认值（f32 / &str / bool）。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

pub const DEFAULT_FONT: &str = "Microsoft YaHei";
pub const DEFAULT_COLOR: &str = "#ffffff";
pub const DEFAULT_BG_COLOR: &str = "#000000";

fn n(v: f64) -> Number {
    Number::from_f64(v).unwrap_or_else(|| Number::from(0))
}

fn to_f32(v: &Option<Number>) -> Option<f32> {
    v.as_ref().and_then(Number::as_f64).map(|x| x as f32)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Style {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<Number>,
    #[serde(default, rename = "bgColor", skip_serializing_if = "Option::is_none")]
    pub bg_color: Option<String>,
    #[serde(default, rename = "bgAlpha", skip_serializing_if = "Option::is_none")]
    pub bg_alpha: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default, rename = "posY", skip_serializing_if = "Option::is_none")]
    pub pos_y: Option<Number>,
    #[serde(default, rename = "posX", skip_serializing_if = "Option::is_none")]
    pub pos_x: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    #[serde(
        default,
        rename = "lineHeight",
        skip_serializing_if = "Option::is_none"
    )]
    pub line_height: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dim: Option<Number>,
    #[serde(default, rename = "titleOn", skip_serializing_if = "Option::is_none")]
    pub title_on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs: Option<Number>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Style {
    pub fn scale_or(&self) -> f32 {
        to_f32(&self.scale).unwrap_or(1.0)
    }
    pub fn color_or(&self) -> &str {
        self.color.as_deref().unwrap_or(DEFAULT_COLOR)
    }
    pub fn shadow_or(&self) -> f32 {
        to_f32(&self.shadow).unwrap_or(0.0)
    }
    pub fn bg_color_or(&self) -> &str {
        self.bg_color.as_deref().unwrap_or(DEFAULT_BG_COLOR)
    }
    pub fn bg_alpha_or(&self) -> f32 {
        to_f32(&self.bg_alpha).unwrap_or(0.0)
    }
    pub fn font_or(&self) -> &str {
        self.font.as_deref().unwrap_or(DEFAULT_FONT)
    }
    pub fn pos_x_or(&self) -> f32 {
        to_f32(&self.pos_x).unwrap_or(0.0)
    }
    pub fn pos_y_or(&self) -> f32 {
        to_f32(&self.pos_y).unwrap_or(0.0)
    }
    pub fn align_or(&self) -> &str {
        self.align.as_deref().unwrap_or("center")
    }
    pub fn line_height_or(&self) -> f32 {
        to_f32(&self.line_height).unwrap_or(1.16)
    }
    pub fn dim_or(&self) -> f32 {
        to_f32(&self.dim).unwrap_or(0.0)
    }
    pub fn title_on_or(&self) -> bool {
        self.title_on.unwrap_or(true)
    }
    pub fn bold_or(&self) -> bool {
        self.bold.unwrap_or(false)
    }
    pub fn fs_or(&self) -> f32 {
        to_f32(&self.fs).unwrap_or(6.56)
    }
    /// `fs` 单位是 cqw（舞台宽的 1%），见 docs/05 §1。
    pub fn font_px(&self, stage_w: f32) -> f32 {
        self.fs_or() * stage_w / 100.0
    }

    /// 正文默认样式（取自旧数据 `style` 样本）。
    pub fn default_body() -> Style {
        Style {
            scale: Some(n(1.0)),
            color: Some(DEFAULT_COLOR.into()),
            shadow: Some(n(0.0)),
            bg_color: Some(DEFAULT_BG_COLOR.into()),
            bg_alpha: Some(n(0.0)),
            font: Some(DEFAULT_FONT.into()),
            pos_y: Some(n(0.0)),
            pos_x: Some(n(0.0)),
            align: Some("center".into()),
            line_height: Some(n(1.16)),
            dim: Some(n(0.0)),
            title_on: Some(true),
            bold: Some(true),
            fs: Some(n(6.56)),
            extra: Map::new(),
        }
    }

    /// `self` 覆盖在 `base` 之上：`self` 为 None 的字段用 `base` 的。
    pub fn merge_over(&self, base: &Style) -> Style {
        Style {
            scale: self.scale.clone().or_else(|| base.scale.clone()),
            color: self.color.clone().or_else(|| base.color.clone()),
            shadow: self.shadow.clone().or_else(|| base.shadow.clone()),
            bg_color: self.bg_color.clone().or_else(|| base.bg_color.clone()),
            bg_alpha: self.bg_alpha.clone().or_else(|| base.bg_alpha.clone()),
            font: self.font.clone().or_else(|| base.font.clone()),
            pos_y: self.pos_y.clone().or_else(|| base.pos_y.clone()),
            pos_x: self.pos_x.clone().or_else(|| base.pos_x.clone()),
            align: self.align.clone().or_else(|| base.align.clone()),
            line_height: self
                .line_height
                .clone()
                .or_else(|| base.line_height.clone()),
            dim: self.dim.clone().or_else(|| base.dim.clone()),
            title_on: self.title_on.or(base.title_on),
            bold: self.bold.or(base.bold),
            fs: self.fs.clone().or_else(|| base.fs.clone()),
            extra: self.extra.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_style_does_not_invent_fields() {
        let v: Value =
            serde_json::from_str(r##"{"color":"#ff0000","shadow":85,"strike":true}"##).unwrap();
        let st: Style = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(st.color_or(), "#ff0000");
        assert_eq!(st.shadow_or(), 85.0);
        assert_eq!(st.fs_or(), 6.56);
        assert_eq!(st.font_or(), "Microsoft YaHei");
        let back = serde_json::to_value(&st).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn merge_over_prefers_self() {
        let base = Style::default_body();
        let over: Style = serde_json::from_str(r#"{"fs":8.0}"#).unwrap();
        let m = over.merge_over(&base);
        assert_eq!(m.fs_or(), 8.0);
        assert_eq!(m.line_height_or(), 1.16);
        assert_eq!(m.font_px(1920.0), 8.0 * 19.2);
    }
}
