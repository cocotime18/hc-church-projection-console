//! 场次：`sessions/index.json` 与 `sessions/<id>.json`（docs/02 §6）。

use crate::plan::Plan;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionsIndex {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default)]
    pub list: Vec<SessionMeta>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionMeta {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default)]
    pub count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    #[serde(default, rename = "fileName", skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionFile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    #[serde(default)]
    pub plan: Plan,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(rel: &str) -> Vec<u8> {
        std::fs::read(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/old-data")
                .join(rel),
        )
        .unwrap()
    }

    #[test]
    fn sessions_index_roundtrip() {
        let raw = fixture("sessions/index.json");
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let idx: SessionsIndex = serde_json::from_slice(&raw).unwrap();
        assert!(idx.list.len() >= 3);
        assert!(idx.current.is_some());
        assert_eq!(serde_json::to_value(&idx).unwrap(), orig);
    }

    #[test]
    fn session_file_roundtrip() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/old-data/sessions");
        let file = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().starts_with("pect"))
            .expect("fixture 里应有场次样本");
        let raw = std::fs::read(file.path()).unwrap();
        let orig: Value = serde_json::from_slice(&raw).unwrap();
        let sf: SessionFile = serde_json::from_slice(&raw).unwrap();
        assert!(!sf.id.is_empty());
        let back = serde_json::to_value(&sf).unwrap();
        if back != orig {
            fn diff(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
                if a == b || out.len() > 20 {
                    return;
                }
                match (a, b) {
                    (Value::Object(x), Value::Object(y)) => {
                        for (k, v) in x {
                            match y.get(k) {
                                None => out.push(format!("`{path}.{k}` 左有右无")),
                                Some(w) => diff(v, w, &format!("{path}.{k}"), out),
                            }
                        }
                        for k in y.keys().filter(|k| !x.contains_key(*k)) {
                            out.push(format!("`{path}.{k}` 左无右有"));
                        }
                    }
                    (Value::Array(x), Value::Array(y)) => {
                        for (i, (v, w)) in x.iter().zip(y.iter()).enumerate() {
                            diff(v, w, &format!("{path}[{i}]"), out);
                        }
                        if x.len() != y.len() {
                            out.push(format!("`{path}` 数组长度 {} != {}", x.len(), y.len()));
                        }
                    }
                    _ => out.push(format!("`{path}` {a} != {b}")),
                }
            }
            let mut out = Vec::new();
            diff(&back, &orig, "$", &mut out);
            panic!("会话往返差异：\n{}", out.join("\n"));
        }
    }
}
