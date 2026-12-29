//! 通知状态（30 秒自动消失，见 docs/04 §10.2 / docs/07 §2）。

use serde::{Deserialize, Serialize};

pub const NOTICE_TTL_MS: i64 = 30_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NoticeState {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub until_ms: i64,
}

impl NoticeState {
    pub fn new(text: impl Into<String>, now_ms: i64) -> Self {
        NoticeState {
            text: text.into(),
            until_ms: now_ms + NOTICE_TTL_MS,
        }
    }
    pub fn is_active(&self, now_ms: i64) -> bool {
        !self.text.is_empty() && now_ms < self.until_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_expires_after_30s() {
        let n = NoticeState::new("请浙C·C12345车主挪车下!", 1_000);
        assert!(n.is_active(1_000));
        assert!(n.is_active(30_999));
        assert!(!n.is_active(31_000));
    }
}
