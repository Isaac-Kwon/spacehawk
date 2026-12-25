//! Text forms of sizes and times.

/// Formats a size with multiples of 1024, one decimal place (rounded down).
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")];
    for (unit, label) in UNITS {
        if bytes >= unit {
            // Integer arithmetic stays exact for any u64.
            let tenths = u128::from(bytes) * 10 / u128::from(unit);
            return format!("{}.{} {label}", tenths / 10, tenths % 10);
        }
    }
    format!("{bytes} B")
}

/// Formats Windows FILETIME ticks (100 ns since 1601-01-01 UTC) as
/// `YYYY-MM-DD HH:MM UTC`. Zero, meaning unknown, is shown as `-`.
pub fn filetime_utc(ticks: u64) -> String {
    if ticks == 0 {
        return "-".to_string();
    }
    let seconds = ticks / 10_000_000;
    let days = seconds / 86_400;
    let in_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        in_day / 3600,
        in_day % 3600 / 60
    )
}

/// Formats FILETIME ticks as ISO 8601 in UTC, `YYYY-MM-DDTHH:MM:SSZ`. `None` for zero,
/// meaning unknown, and for damaged times after the year 9999, which would need more digits.
pub fn filetime_iso8601(ticks: u64) -> Option<String> {
    let seconds = ticks / 10_000_000;
    let in_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(seconds / 86_400);
    (ticks != 0 && year <= 9999).then(|| {
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            in_day / 3600,
            in_day % 3600 / 60,
            in_day % 60
        )
    })
}

/// The Gregorian date of a day counted from 1601-01-01.
///
/// 1601 is the first year of a 400-year cycle, so the cycle, century, four-year group
/// and year can be peeled off in turn. `days` comes from a `u64` of ticks divided by
/// 864e9, so none of the arithmetic can overflow.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let cycles = days / 146_097;
    let mut rest = days % 146_097;
    let centuries = (rest / 36_524).min(3);
    rest -= centuries * 36_524;
    let groups = rest / 1461;
    rest %= 1461;
    let years = (rest / 365).min(3);
    rest -= years * 365;
    let year = 1601 + cycles * 400 + centuries * 100 + groups * 4 + years;

    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let february = if leap { 29 } else { 28 };
    let lengths = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    for (month, length) in (1..).zip(lengths) {
        if rest < length {
            return (year, month, rest + 1);
        }
        rest -= length;
    }
    // Not reached: the twelve lengths add up to the whole year.
    (year, 12, rest + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKS_PER_DAY: u64 = 864_000_000_000;

    #[test]
    fn formats_binary_units() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(17), "17 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(5 << 20), "5.0 MiB");
        assert_eq!(human_bytes(3 << 29), "1.5 GiB");
        assert_eq!(human_bytes(u64::MAX), "17179869183.9 GiB");
    }

    #[test]
    fn formats_filetimes() {
        assert_eq!(filetime_utc(0), "-");
        assert_eq!(filetime_utc(1), "1601-01-01 00:00 UTC");
        assert_eq!(
            filetime_utc(116_444_736_000_000_000),
            "1970-01-01 00:00 UTC"
        );
        assert_eq!(
            filetime_utc(13_442_666_640 * 10_000_000),
            "2026-12-25 10:04 UTC"
        );
        assert!(filetime_utc(u64::MAX).ends_with(" UTC"));
    }

    #[test]
    fn formats_iso_8601() {
        assert_eq!(filetime_iso8601(0), None);
        assert_eq!(filetime_iso8601(u64::MAX), None);
        assert_eq!(
            filetime_iso8601(13_442_666_645 * 10_000_000 + 9_999_999).as_deref(),
            Some("2026-12-25T10:04:05Z")
        );
    }

    #[test]
    fn handles_leap_days_and_cycle_ends() {
        // 2000-02-29 and 2000-12-31 (the last day of a 400-year cycle).
        assert_eq!(civil_from_days(145_790), (2000, 2, 29));
        assert_eq!(civil_from_days(146_096), (2000, 12, 31));
        assert_eq!(civil_from_days(146_097), (2001, 1, 1));
        // 1700 is not a leap year.
        assert_eq!(filetime_utc(36_218 * TICKS_PER_DAY), "1700-03-01 00:00 UTC");
    }
}
