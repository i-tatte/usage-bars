//! 時刻の解析と、表示用の文字列。

/// ISO 8601 の日時（`2026-12-08T07:59:59.842344+00:00`, `2026-12-15T02:56:49Z`）を Unix 秒にする。
/// タイムゾーンの指定がなければ UTC とみなす。秒未満は切り捨てる。
pub fn parse_iso8601(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = std::str::from_utf8(&b[r]).ok()?;
        if !t.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        t.parse().ok()
    };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut i = 19;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    let offset = match b.get(i) {
        None => 0,
        Some(b'Z' | b'z') if i + 1 == b.len() => 0,
        Some(&c @ (b'+' | b'-')) => {
            let rest: Vec<u8> = b[i + 1..].iter().copied().filter(|&c| c != b':').collect();
            if rest.len() != 4 || !rest.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let oh = ((rest[0] - b'0') * 10 + (rest[1] - b'0')) as i64;
            let om = ((rest[2] - b'0') * 10 + (rest[3] - b'0')) as i64;
            let v = oh * 3600 + om * 60;
            if c == b'+' {
                v
            } else {
                -v
            }
        }
        _ => return None,
    };
    let days = days_from_civil(y, mo as u32, d as u32);
    Some(days * 86400 + h * 3600 + mi * 60 + sec - offset)
}

/// 1970-01-01 からの日数（Howard Hinnant のアルゴリズム）
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// リセットまでの時間。`3h12m`、`6d21h`、`45m` の形にする。
pub fn fmt_remaining(secs: i64) -> String {
    let m = secs.max(0) / 60;
    let (d, h, mm) = (m / 1440, m / 60 % 24, m % 60);
    if d > 0 {
        format!("{d}d{h:02}h")
    } else if h > 0 {
        format!("{h}h{mm:02}m")
    } else {
        format!("{mm}m")
    }
}

const WDAY: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];

/// リセット時刻。7日枠は曜日を付ける。
pub fn fmt_clock(wday: Option<u16>, hour: u16, minute: u16) -> String {
    match wday {
        Some(w) => format!("{} {hour:02}:{minute:02}", WDAY[(w % 7) as usize]),
        None => format!("{hour:02}:{minute:02}"),
    }
}

/// 表示用にリセット時刻を分単位へ丸める（`07:59:59.84` は `08:00` と出す）。
pub fn round_to_minute(t: i64) -> i64 {
    (t + 30).div_euclid(60) * 60
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_variants() {
        assert_eq!(parse_iso8601("1970-01-01T00:00:00Z"), Some(0));
        // date -d 2026-12-15T02:56:49Z +%s
        assert_eq!(parse_iso8601("2026-12-15T02:56:49Z"), Some(1797303409));
        assert_eq!(parse_iso8601("2026-12-08T07:59:59.842344+00:00"), Some(1796716799));
        assert_eq!(parse_iso8601("2026-12-08T16:59:59+09:00"), Some(1796716799));
        assert_eq!(parse_iso8601("2026-12-08T02:29:59-0530"), Some(1796716799));
        assert_eq!(parse_iso8601("2026-12-08T07:59:59"), Some(1796716799));
        assert_eq!(parse_iso8601("2024-02-29T12:00:00Z"), Some(1709208000));
    }

    #[test]
    fn iso_rejects_garbage() {
        for s in ["", "2026-12-08", "2026/12/08T07:59:59Z", "2026-13-08T07:59:59Z", "2026-12-08T07:59:59X", "2026-12-08T07:59:59+9"] {
            assert_eq!(parse_iso8601(s), None, "{s}");
        }
    }

    #[test]
    fn remaining() {
        assert_eq!(fmt_remaining(0), "0m");
        assert_eq!(fmt_remaining(59), "0m");
        assert_eq!(fmt_remaining(45 * 60), "45m");
        assert_eq!(fmt_remaining(3 * 3600 + 12 * 60 + 5), "3h12m");
        assert_eq!(fmt_remaining(3600), "1h00m");
        assert_eq!(fmt_remaining(6 * 86400 + 21 * 3600 + 59 * 60), "6d21h");
        assert_eq!(fmt_remaining(86400), "1d00h");
        assert_eq!(fmt_remaining(-5), "0m");
    }

    #[test]
    fn clock() {
        assert_eq!(fmt_clock(None, 7, 5), "07:05");
        assert_eq!(fmt_clock(Some(3), 12, 0), "水 12:00");
        assert_eq!(fmt_clock(Some(0), 0, 0), "日 00:00");
    }

    #[test]
    fn rounding() {
        assert_eq!(round_to_minute(1796716799), 1796716800);
        assert_eq!(round_to_minute(1796716800 + 29), 1796716800);
        assert_eq!(round_to_minute(1796716800 + 30), 1796716860);
    }
}
