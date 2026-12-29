//! 时间戳与 ID（docs/03 §1.1 `ids`）。

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 毫秒时间戳（旧版 ID/at 的同一口径）。
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn pseudo_rand() -> u32 {
    static STATE: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let mut x = STATE.fetch_add(1, Ordering::Relaxed) ^ nanos;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    x
}

/// 生成唯一 ID：`<prefix><ms>_<seq>_<rand4>`，如 `page_1797582192475_0_8f3a`。
pub fn gen_id(prefix: &str) -> String {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!(
        "{prefix}{}_{}_{:04x}",
        now_ms(),
        seq,
        pseudo_rand() & 0xFFFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_prefixed() {
        let a = gen_id("page_");
        let b = gen_id("page_");
        assert!(a.starts_with("page_"));
        assert_ne!(a, b);
    }

    #[test]
    fn now_ms_is_reasonable() {
        // 2026-01-01 之后
        assert!(now_ms() > 1_767_225_600_000);
    }
}
