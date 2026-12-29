//! 本地时间格式化（场次 `at` 用 `YYYY-MM-DD HH:MM`）。

use time::OffsetDateTime;

pub fn now_local() -> String {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute()
    )
}

/// P8-5：UTC ISO8601（`YYYY-MM-DDTHH:MM:SSZ`，状态文件 `updated` 用）。
pub fn now_iso() -> String {
    let now = OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// epoch 毫秒 → 本机时区 `HH:MM:SS`（舞台 clock 组件用）。
pub fn local_hms_ms(now_ms: i64) -> String {
    use time::UtcOffset;
    let utc = OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000)
        .unwrap_or_else(|_| OffsetDateTime::now_utc());
    let off = OffsetDateTime::now_local()
        .map(|l| l.offset())
        .unwrap_or(UtcOffset::UTC);
    let t = utc.to_offset(off);
    format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_iso_is_utc_zulu() {
        let s = now_iso();
        assert_eq!(s.len(), 20);
        assert!(s.ends_with('Z'), "{s}");
        assert_eq!(&s[10..11], "T");
    }

    #[test]
    fn format_is_yyyy_mm_dd_hh_mm() {
        let s = now_local();
        assert_eq!(s.len(), 16);
        assert_eq!(&s[4..5], "-");
        assert_eq!(&s[10..11], " ");
        assert_eq!(&s[13..14], ":");
    }

    #[test]
    fn local_hms_ms_is_hh_mm_ss() {
        let s = local_hms_ms(1_700_000_000_000);
        assert_eq!(s.len(), 8);
        assert_eq!(s.as_bytes()[2], b':');
        assert_eq!(s.as_bytes()[5], b':');
    }
}
