//! 模板结构、解析与出口兜底（docs/02 §3、docs/01 P2-4 的精简版）。

use crate::plan::{ItemKind, Plan};
use crate::settings::Settings;
use crate::style::Style;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LangStyles {
    #[serde(default)]
    pub title: Style,
    #[serde(default)]
    pub body: Style,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Template {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub langs: BTreeMap<String, LangStyles>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Template {
    pub fn is_fixed(&self) -> bool {
        self.fixed.unwrap_or(false)
    }

    pub fn styles_for(&self, lang: &str) -> Option<&LangStyles> {
        self.langs.get(lang).or_else(|| self.langs.values().next())
    }
}

/// 解析模板：先按「名字 + kind」精确匹配（旧版 `defaultTplOf` 语义：同名模板 song/bible 各一份时
/// 必须取同类那份）；再退到该 kind 的固定模板；最后该 kind 的第一个。
/// 不再回退到「任意 kind 的同名模板」——歌曲模板绝不能顶给经文（反之亦然），跨类型一律不匹配。
pub fn resolve_for<'a>(templates: &'a [Template], kind: &str, name: &str) -> Option<&'a Template> {
    if !name.is_empty() {
        if let Some(t) = templates.iter().find(|t| t.name == name && t.kind == kind) {
            return Some(t);
        }
    }
    templates
        .iter()
        .find(|t| t.kind == kind && t.is_fixed())
        .or_else(|| templates.iter().find(|t| t.kind == kind))
}

/// 模板种类（与 hc-core `template_kind_for` 同口径）：经文 → `bible`，诗歌 / 歌曲文本（首行＝歌名）→ `song`；
/// 普通文本、通知、倒计时和媒体节目没有模板类别（None）——不继承、不自动套、也不参与「套全部」。
pub fn template_kind_for_item(item: &crate::plan::PlanItem) -> Option<&'static str> {
    match item.kind() {
        ItemKind::Bible => Some("bible"),
        ItemKind::Poem => Some("song"),
        ItemKind::Text if item.is_song_text() => Some("song"),
        _ => None,
    }
}

/// 出口兜底：缺 tpl / tplId 指向不存在的模板时，按 `settings.defaultTpl` → 固定模板 → 同 kind 第一个补齐。
/// 普通文本/通知/倒计时/媒体（None）不补模板，反而把旧版兜底写进去的模板身份残留清掉。
/// 返回改动过的 item 数。
pub fn ensure_plan_templates(
    plan: &mut Plan,
    templates: &[Template],
    settings: &Settings,
) -> usize {
    let mut changed = 0;
    for item in plan.items.iter_mut() {
        let Some(kind) = template_kind_for_item(item) else {
            let mut touched = false;
            for key in [
                "tpl",
                "tplId",
                "tplAt",
                "tplCustom",
                "tplEdited",
                "tplLayout",
            ] {
                if item.fields.remove(key).is_some() {
                    touched = true;
                }
            }
            if touched {
                changed += 1;
            }
            continue;
        };
        let default_name = settings
            .default_tpl
            .get(kind)
            .map(String::as_str)
            .unwrap_or("");
        let cur_name = item.tpl().unwrap_or("").to_string();
        let cur_id = item.get("tplId").and_then(Value::as_i64);
        let cur_ok = !cur_name.is_empty()
            && match templates
                .iter()
                .find(|t| t.name == cur_name && t.kind == kind)
            {
                Some(t) => cur_id.map_or(true, |id| id == t.id),
                None => false,
            };
        if cur_ok {
            continue;
        }
        let chosen = resolve_for(templates, kind, default_name)
            .or_else(|| resolve_for(templates, kind, &cur_name));
        if let Some(t) = chosen {
            item.set("tpl", t.name.clone());
            item.set("tplId", t.id);
            changed += 1;
        }
    }
    changed
}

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
    fn templates_roundtrip_exact() {
        let raw = fixture("templates.json");
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let tpls: Vec<Template> = serde_json::from_slice(&raw).unwrap();
        assert_eq!(tpls.len(), 2);
        let back = serde_json::to_value(&tpls).unwrap();
        assert_eq!(back, orig);
    }

    #[test]
    fn resolve_prefers_name_then_fixed() {
        let tpls: Vec<Template> = serde_json::from_slice(&fixture("templates.json")).unwrap();
        let by_name = resolve_for(&tpls, "song", "999").unwrap();
        assert_eq!(by_name.name, "999");
        let by_kind = resolve_for(&tpls, "bible", "不存在").unwrap();
        assert_eq!(by_kind.kind, "bible");
        // 同名模板 song/bible 各一份时，必须按 kind 取同类那份（旧版 defaultTplOf 语义），
        // 不能因为 song 排在前面就把 song 模板套到经文上。
        let song = resolve_for(&tpls, "song", "999").unwrap();
        let bible = resolve_for(&tpls, "bible", "999").unwrap();
        assert_eq!(song.kind, "song");
        assert_eq!(bible.kind, "bible");
        assert_ne!(
            song.id, bible.id,
            "同名不同 kind 的模板 id 不同，bible 必须解析到经文模板"
        );
    }

    #[test]
    fn ensure_plan_templates_fills_missing_but_keeps_existing() {
        let mut plan = Plan::load_bytes(&fixture("plan.json")).unwrap();
        let tpls: Vec<Template> = serde_json::from_slice(&fixture("templates.json")).unwrap();
        let settings: Settings = serde_json::from_slice(&fixture("settings.json")).unwrap();
        let expect_fill = plan
            .items
            .iter()
            .filter(|i| template_kind_for_item(i).is_some() && i.tpl().is_none())
            .count();
        let has_residue = |i: &crate::plan::PlanItem| {
            [
                "tpl",
                "tplId",
                "tplAt",
                "tplCustom",
                "tplEdited",
                "tplLayout",
            ]
            .iter()
            .any(|k| i.get(k).is_some())
        };
        let expect_clean = plan
            .items
            .iter()
            .filter(|i| template_kind_for_item(i).is_none() && has_residue(i))
            .count();
        assert!(expect_clean > 0, "夹具里应有普通文本/视频项带旧版残留 tpl");
        let before: Vec<Option<String>> = plan
            .items
            .iter()
            .map(|i| i.tpl().map(String::from))
            .collect();
        let changed = ensure_plan_templates(&mut plan, &tpls, &settings);
        assert_eq!(
            changed,
            expect_fill + expect_clean,
            "歌曲/经文补齐模板 + 普通文本/视频清掉模板身份残留"
        );
        for (b, it) in before.iter().zip(plan.items.iter()) {
            if template_kind_for_item(it).is_some() {
                if let Some(name) = b {
                    assert_eq!(it.tpl(), Some(name.as_str()), "原有模板名不变");
                }
                assert!(it.tpl().is_some(), "补齐后都有模板");
            } else {
                assert_eq!(it.tpl(), None, "普通文本/视频不得挂歌曲或经文模板");
                assert!(it.get("tplId").is_none(), "也不得留 tplId 残留");
                assert!(it.get("tplAt").is_none(), "也不得留 tplAt 残留");
            }
        }

        let mut new_poem = crate::plan::PlanItem::new(ItemKind::Poem, "新歌");
        new_poem.fields.insert("x".into(), Value::Null);
        plan.items.push(new_poem);
        let changed = ensure_plan_templates(&mut plan, &tpls, &settings);
        assert_eq!(changed, 1);
        let tpl_name = plan.items.last().unwrap().tpl().unwrap().to_string();
        assert_eq!(tpl_name, "999");
    }

    #[test]
    fn resolve_for_never_falls_back_to_other_kind() {
        // 只有歌模板「999」时，按经文 kind 查「999」绝不能把歌模板顶给经文；
        // 没有经文模板就返回 None，由调用方决定回落到默认样式。
        let song_only = vec![Template {
            id: 1,
            name: "999".into(),
            kind: "song".into(),
            ..Default::default()
        }];
        assert!(resolve_for(&song_only, "bible", "999").is_none());
        assert!(resolve_for(&song_only, "bible", "").is_none());
    }

    #[test]
    fn text_item_only_counts_as_song_when_song_text() {
        let plan = Plan::load_bytes(&fixture("plan.json")).unwrap();
        let poster = &plan.items[0];
        assert_eq!(
            template_kind_for_item(poster),
            None,
            "示例教会是普通文本，不归歌曲模板"
        );
        let video = plan
            .items
            .iter()
            .find(|i| i.kind() == ItemKind::Video)
            .expect("fixture 应有视频项");
        assert_eq!(template_kind_for_item(video), None, "视频节目不归歌曲模板");
    }
}
