//! Understanding what the user types: sizes, dates and what to scan.

use std::path::PathBuf;

use hawk_model::zone::TimeZone;
use hawk_platform::DriveLetter;

use super::zone;

const TICKS_PER_DAY: u64 = 864_000_000_000;
/// Longest accepted input; anything longer is a mistake.
const MAX_INPUT: usize = 64;

/// What a scan covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ScanTarget {
    /// One or more whole drives.
    Drives(Vec<DriveLetter>),
    /// One folder, as an absolute path.
    Folder(PathBuf),
}

impl ScanTarget {
    /// Reads `C:`, several drives such as `C: D:` or `C:;D:`, or an absolute folder path,
    /// with or without quotation marks. The path is not checked on disk. A drive root such
    /// as `C:\` means the drive.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(text)
            .trim();
        let mut drives = Vec::new();
        let mut only_drives = true;
        for part in text.split([' ', ',', ';']).filter(|part| !part.is_empty()) {
            match DriveLetter::parse(part) {
                Some(drive) if drives.contains(&drive) => {}
                Some(drive) => drives.push(drive),
                None => only_drives = false,
            }
        }
        if only_drives && !drives.is_empty() {
            return Some(Self::Drives(drives));
        }

        // Written out instead of `Path::is_absolute`, which knows only the paths of the
        // system it runs on.
        let path = text.replace('/', "\\");
        let has_drive = path.get(..3).and_then(DriveLetter::parse).is_some();
        let is_share = path.strip_prefix(r"\\").is_some_and(|rest| {
            // Not a device path such as `\\.\C:`.
            let mut parts = rest.split('\\');
            let mut named = || {
                parts
                    .next()
                    .is_some_and(|part| !matches!(part, "" | "." | "?"))
            };
            named() && named()
        });
        let is_long = path
            .strip_prefix(r"\\?\")
            .is_some_and(|rest| rest.get(..3).and_then(DriveLetter::parse).is_some());
        (has_drive || is_share || is_long).then(|| Self::Folder(PathBuf::from(path)))
    }

    /// The paths to scan, one for each drive.
    pub(crate) fn roots(&self) -> Vec<PathBuf> {
        match self {
            Self::Drives(drives) => drives.iter().map(|drive| drive.root()).collect(),
            Self::Folder(path) => vec![path.clone()],
        }
    }

    /// Text that [`parse`](Self::parse) reads back, also used as the caption.
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Drives(drives) => drives
                .iter()
                .map(DriveLetter::to_string)
                .collect::<Vec<_>>()
                .join(" "),
            Self::Folder(path) => path.display().to_string(),
        }
    }
}

/// Reads a size such as `100 MB`, `1.5GiB`, `2g`, `1,500` or `700 KB`. Units are always
/// multiples of 1024; a number alone is in bytes.
pub(crate) fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.len() > MAX_INPUT {
        return None;
    }
    let digits_end = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(digits_end);
    let shift = match unit.trim().to_lowercase().as_str() {
        "" | "b" | "byte" | "bytes" | "바이트" => 0,
        "k" | "kb" | "kib" => 10,
        "m" | "mb" | "mib" => 20,
        "g" | "gb" | "gib" => 30,
        "t" | "tb" | "tib" => 40,
        _ => return None,
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if (whole.is_empty() && fraction.is_empty()) || fraction.contains(['.', ',']) {
        return None;
    }
    let whole: u128 = match without_separators(whole)?.as_str() {
        "" => 0,
        digits => digits.parse().ok()?,
    };
    let mut bytes = whole.checked_mul(1 << shift)?;
    // More digits than this cannot change the result by a byte.
    let fraction = fraction.get(..fraction.len().min(18))?;
    if !fraction.is_empty() {
        let scale = 10u128.checked_pow(u32::try_from(fraction.len()).ok()?)?;
        let part = fraction.parse::<u128>().ok()?.checked_mul(1 << shift)? / scale;
        bytes = bytes.checked_add(part)?;
    }
    u64::try_from(bytes).ok()
}

/// Removes commas from `1,234,567`. Commas anywhere else are refused, because `1,5` may be
/// meant as a decimal number.
fn without_separators(number: &str) -> Option<String> {
    let mut groups = number.split(',');
    let first = groups.next()?;
    let mut digits = first.to_string();
    for group in groups {
        if group.len() != 3 || first.is_empty() || first.len() > 3 {
            return None;
        }
        digits.push_str(group);
    }
    Some(digits)
}

/// Which end of a day a date stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DayEdge {
    /// Its first moment.
    Start,
    /// Its last moment.
    End,
}

/// Reads a date such as `2025-01-31`, `2025/1/31`, `2025. 1. 31.` or `20250131` and gives
/// one end of that day in the time zone of the computer as FILETIME ticks in UTC.
pub(crate) fn parse_date(text: &str, edge: DayEdge) -> Option<u64> {
    parse_date_in(zone::local(), text, edge)
}

fn parse_date_in(zone: &TimeZone, text: &str, edge: DayEdge) -> Option<u64> {
    let text = text.trim();
    if text.len() > MAX_INPUT {
        return None;
    }
    let (year, month, day) = if text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit()) {
        (text.get(..4)?, text.get(4..6)?, text.get(6..)?)
    } else {
        let text = text.strip_suffix('.').unwrap_or(text);
        let mut parts = text.split(['-', '/', '.']).map(str::trim);
        let date = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        date
    };
    let number = |digits: &str, longest: usize| -> Option<u64> {
        let valid = (1..=longest).contains(&digits.len());
        let valid = valid && digits.bytes().all(|b| b.is_ascii_digit());
        valid.then(|| digits.parse().ok()).flatten()
    };
    let days = days_since_1601(number(year, 4)?, number(month, 2)?, number(day, 2)?)?;
    let start = days.checked_mul(TICKS_PER_DAY)?;
    match edge {
        DayEdge::Start => Some(zone.first_at(start)),
        DayEdge::End => Some(zone.last_at(start.checked_add(TICKS_PER_DAY - 1)?)),
    }
}

/// Days from 1601-01-01 to a Gregorian date; `None` for earlier or impossible dates.
fn days_since_1601(year: u64, month: u64, day: u64) -> Option<u64> {
    let years = year.checked_sub(1601)?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let february = if leap { 29 } else { 28 };
    let lengths = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let index = usize::try_from(month.checked_sub(1)?).ok()?;
    if day == 0 || day > *lengths.get(index)? {
        return None;
    }
    let before_month: u64 = lengths.iter().take(index).sum();
    let leap_days = years / 4 - years / 100 + years / 400;
    Some(years * 365 + leap_days + before_month + day - 1)
}

#[cfg(test)]
mod tests {
    use hawk_model::format::filetime_utc;

    use super::*;

    #[test]
    fn reads_sizes_in_multiples_of_1024() {
        for (text, bytes) in [
            ("0", 0),
            ("1500", 1500),
            ("1,500", 1500),
            ("1,234,567 B", 1_234_567),
            ("100 MB", 100 << 20),
            ("100MiB", 100 << 20),
            (" 2 g ", 2 << 30),
            ("1.5 GB", 3 << 29),
            (".5k", 512),
            ("1.K", 1024),
            ("4 TB", 4 << 40),
            ("0.1 KB", 102),
            ("10 바이트", 10),
            ("18446744073709551615", u64::MAX),
        ] {
            assert_eq!(parse_size(text), Some(bytes), "{text:?}");
        }
        for bad in [
            "",
            "MB",
            ".",
            "-1",
            "1,5 MB",
            "1234,567",
            ",123",
            "1.2.3",
            "1 XB",
            "1 MB 2",
            "18446744073709551616",
            "99999999999999 TB",
            "한",
        ] {
            assert_eq!(parse_size(bad), None, "{bad:?}");
        }
        assert_eq!(parse_size(&"9".repeat(1000)), None);
        assert_eq!(parse_size("1.99999999999999999999999 KB"), Some(2047));
    }

    #[test]
    fn reads_dates() {
        for text in [
            "2025-01-31",
            "2025/1/31",
            "2025.1.31",
            "2025. 1. 31.",
            " 20250131 ",
        ] {
            let start = parse_date(text, DayEdge::Start).expect(text);
            assert_eq!(filetime_utc(start), "2025-01-31 00:00 UTC", "{text:?}");
            let end = parse_date(text, DayEdge::End).expect(text);
            assert_eq!(filetime_utc(end), "2025-01-31 23:59 UTC", "{text:?}");
            assert_eq!(filetime_utc(end + 1), "2025-02-01 00:00 UTC", "{text:?}");
        }
        for bad in [
            "",
            "2025",
            "2025-01",
            "2025-13-01",
            "2025-00-01",
            "2025-02-29",
            "2025-04-31",
            "1900-02-29",
            "1600-01-01",
            "2025-1-1-1",
            "2025-1-+1",
            "31-01-2025",
            "yesterday",
        ] {
            assert_eq!(parse_date(bad, DayEdge::Start), None, "{bad:?}");
        }
    }

    #[test]
    fn dates_are_days_of_the_time_zone() {
        let korea = TimeZone::find(|_| Some(540)).expect("a zone");
        let read = |edge| parse_date_in(&korea, "2025-01-31", edge).expect("a date");
        assert_eq!(filetime_utc(read(DayEdge::Start)), "2025-01-30 15:00 UTC");
        assert_eq!(filetime_utc(read(DayEdge::End)), "2025-01-31 14:59 UTC");
        assert_eq!(read(DayEdge::End) - read(DayEdge::Start), TICKS_PER_DAY - 1);
    }

    #[test]
    fn dates_agree_with_the_formatter() {
        // Every day of some years around the exceptions to the leap year rule.
        for year in [1601, 1700, 1896, 1900, 2000, 2024, 2025, 2100, 9999] {
            for month in 1..=12 {
                for day in 1..=31 {
                    let text = format!("{year:04}-{month:02}-{day:02}");
                    let Some(start) = parse_date(&text, DayEdge::End) else {
                        assert!(day > 28, "{text}");
                        continue;
                    };
                    assert_eq!(filetime_utc(start), format!("{text} 23:59 UTC"));
                }
            }
        }
    }

    #[test]
    fn reads_targets() {
        let drive = |letter: &str| DriveLetter::parse(letter).expect("a drive");
        let drives = |letters: &[&str]| {
            Some(ScanTarget::Drives(
                letters.iter().map(|letter| drive(letter)).collect(),
            ))
        };
        let folder = |path: &str| Some(ScanTarget::Folder(PathBuf::from(path)));
        assert_eq!(ScanTarget::parse(" c: "), drives(&["C:"]));
        assert_eq!(ScanTarget::parse(r"C:\"), drives(&["C:"]));
        assert_eq!(ScanTarget::parse(r"C:, d:\;C:"), drives(&["C:", "D:"]));
        assert_eq!(ScanTarget::parse(r"C:\Users"), folder(r"C:\Users"));
        assert_eq!(
            ScanTarget::parse("\"D:/My files, old\""),
            folder(r"D:\My files, old")
        );
        assert_eq!(ScanTarget::parse(r"\\nas\share"), folder(r"\\nas\share"));
        assert_eq!(ScanTarget::parse(r"\\?\C:\long"), folder(r"\\?\C:\long"));
        for bad in [
            "",
            "Users",
            r"..\Users",
            r"\Users",
            "C:Users",
            r"\\nas",
            r"\\.\C:",
            r"\\?\Volume{0}\",
            "C: Users",
        ] {
            assert_eq!(ScanTarget::parse(bad), None, "{bad:?}");
        }
        for text in ["C: D:", r"C:\한글 폴더"] {
            let target = ScanTarget::parse(text).expect(text);
            assert_eq!(target.text(), text);
            assert_eq!(ScanTarget::parse(&target.text()), Some(target));
        }
    }
}
