//! How much space shadow copies (restore points) take, from `vssadmin.exe`.
//!
//! There is no safe API for this. `vssadmin` needs administrator rights, and its output is
//! localized and in the console code page. So the parser never looks at words, only at
//! what is the same in every language: the volume names, and lines ending in a number, a
//! unit and a percentage in parentheses. It relies on the order used, allocated, maximum.
//! Whatever does not fit exactly is an error, which callers show as "unidentified",
//! **never as 0**.

use std::fmt;
use std::time::Duration;

use crate::{DriveLetter, PlatformError, launch};

/// `vssadmin` normally answers within a second, but can wait for a busy VSS service.
const TIME_LIMIT: Duration = Duration::from_secs(30);

/// The storage of the shadow copies of one volume. `vssadmin` prints about three
/// significant digits, so all sizes are rounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowStorage {
    /// Bytes in use by shadow copies.
    pub used: u64,
    /// Bytes set aside on the storage volume. This is what is missing from free space.
    pub allocated: u64,
    /// Upper limit in bytes; `None` if there is none.
    pub maximum: Option<u64>,
    /// Whether the storage is on the volume itself. If not, it takes no space there.
    pub on_same_volume: bool,
}

/// Why the shadow storage is unidentified.
#[derive(Debug)]
pub enum VssError {
    /// `vssadmin` could not be run, did not finish in time, or reported failure. The last
    /// happens without administrator rights, and presumably when nothing is stored.
    Failed(PlatformError),
    /// The output did not have the expected form.
    Unrecognized(&'static str),
}

impl fmt::Display for VssError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // The program's own message is localized and not in UTF-8, so it is left out.
            Self::Failed(PlatformError::Command { status, .. }) => {
                f.write_str("vssadmin failed")?;
                if let Some(status) = status {
                    write!(f, " with exit code {status}")?;
                }
                f.write_str(
                    "; it needs administrator rights, and may also fail when there is no \
                     shadow storage",
                )
            }
            Self::Failed(error) => write!(f, "vssadmin could not be used: {error}"),
            Self::Unrecognized(what) => write!(f, "vssadmin output not understood: {what}"),
        }
    }
}

impl std::error::Error for VssError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Failed(error) => Some(error),
            Self::Unrecognized(_) => None,
        }
    }
}

/// The shadow copy storage of `drive`. **Blocking**, for up to about 30 seconds. An error
/// means "unidentified", never "none".
pub fn shadow_storage(drive: DriveLetter) -> Result<ShadowStorage, VssError> {
    let output = launch::list_shadow_storage(drive, TIME_LIMIT).map_err(VssError::Failed)?;
    parse(&output.stdout, drive)
}

/// Works on bytes because the encoding is unknown. In the console code pages digits,
/// `( ) : . , %` and spaces are never part of another character.
fn parse(output: &[u8], drive: DriveLetter) -> Result<ShadowStorage, VssError> {
    use VssError::Unrecognized;

    if output.contains(&0) {
        return Err(Unrecognized("it is not text in a console code page"));
    }
    let mut volumes = Vec::new();
    let mut amounts = Vec::new();
    for line in output.split(|byte| matches!(byte, b'\r' | b'\n')) {
        let line = line.trim_ascii();
        if let Some(volume) = Volume::parse(line) {
            if volumes.len() >= 2 {
                return Err(Unrecognized("more than one storage association"));
            }
            volumes.push(volume);
        } else if let Some(amount) = strip_percentage(line) {
            if volumes.len() != 2 || amounts.len() >= 3 {
                return Err(Unrecognized("a size in an unexpected place"));
            }
            amounts.push(amount);
        } else if !volumes.is_empty() && !line.is_empty() {
            return Err(Unrecognized("an unexpected line"));
        }
    }
    let [of, storage] = volumes.as_slice() else {
        return Err(Unrecognized("no storage association"));
    };
    let &[used, allocated, maximum] = amounts.as_slice() else {
        return Err(Unrecognized("not three sizes"));
    };
    if of.letter != Some(drive) {
        return Err(Unrecognized("it is about another volume"));
    }

    let used = parse_amount(used).ok_or(Unrecognized("the used size"))?;
    let allocated = parse_amount(allocated).ok_or(Unrecognized("the allocated size"))?;
    // "No limit" is a localized word instead of a number.
    let maximum = if maximum.iter().any(u8::is_ascii_digit) {
        Some(parse_amount(maximum).ok_or(Unrecognized("the maximum size"))?)
    } else {
        None
    };
    // The order is only an assumption, so it must at least be plausible. Both sides are
    // rounded, hence the tolerance.
    let exceeds = |small: u64, large: u64| small > large.saturating_add(large / 50);
    if exceeds(used, allocated) || maximum.is_some_and(|maximum| exceeds(allocated, maximum)) {
        return Err(Unrecognized("the sizes are not in the expected order"));
    }
    Ok(ShadowStorage {
        used,
        allocated,
        maximum,
        on_same_volume: of.guid == storage.guid,
    })
}

/// A line ending in `(C:)\\?\Volume{...}\`.
struct Volume {
    letter: Option<DriveLetter>,
    guid: Vec<u8>,
}

impl Volume {
    fn parse(line: &[u8]) -> Option<Self> {
        const PREFIX: &[u8] = br"\\?\Volume{";
        const GUID_LEN: usize = 36;
        let name = line.strip_suffix(br"}\")?;
        let (rest, guid) = name.split_at_checked(name.len().checked_sub(GUID_LEN)?)?;
        let label = rest.strip_suffix(PREFIX)?;
        if !guid
            .iter()
            .all(|byte| byte.is_ascii_hexdigit() || *byte == b'-')
        {
            return None;
        }
        let letter = match label {
            [.., b'(', letter, b':', b')'] => {
                DriveLetter::parse(&format!("{}:", char::from(*letter)))
            }
            _ => None,
        };
        Some(Self {
            letter,
            guid: guid.to_ascii_lowercase(),
        })
    }
}

/// What precedes a final `(12%)`, or `None` if the line does not end like that.
fn strip_percentage(line: &[u8]) -> Option<&[u8]> {
    let inner = line.strip_suffix(b")")?.trim_ascii_end();
    let inner = trim_no_break(inner.strip_suffix(b"%")?);
    let digits = inner
        .iter()
        .rev()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let (rest, digits) = inner.split_at_checked(inner.len().checked_sub(digits)?)?;
    let percent: u32 = std::str::from_utf8(digits).ok()?.parse().ok()?;
    if percent > 100 {
        return None;
    }
    rest.trim_ascii_end().strip_suffix(b"(").map(trim_no_break)
}

/// The size at the end of `label: 5.28 GB`, in bytes.
fn parse_amount(text: &[u8]) -> Option<u64> {
    let last_digit = text.iter().rposition(u8::is_ascii_digit)?;
    let (head, unit) = text.split_at_checked(last_digit.checked_add(1)?)?;
    let start = head
        .iter()
        .rposition(|byte| !matches!(byte, b'0'..=b'9' | b'.' | b','))?
        .checked_add(1)?;
    let (label, number) = head.split_at_checked(start)?;
    // A digit in the label would mean that this is only the last group of a number, as in
    // "1 023 MB". A minus sign or a letter before the number is not expected either.
    let separated = label
        .last()
        .is_some_and(|&byte| matches!(byte, b' ' | b'\t' | b':') || !byte.is_ascii());
    if !separated || label.iter().any(u8::is_ascii_digit) {
        return None;
    }

    let unit = trim_no_break(unit);
    if number == b"0" && !unit.is_empty() {
        // Nothing is nothing in any unit, and "bytes" is translated.
        return Some(0);
    }
    let mut parts = number.split(|byte| matches!(byte, b'.' | b','));
    let whole = parse_digits(parts.next()?, 4)?;
    let hundredths = match parts.next() {
        None => 0,
        Some(tenths @ [_]) => parse_digits(tenths, 1)?.checked_mul(10)?,
        Some(digits @ [_, _]) => parse_digits(digits, 2)?,
        // Three digits may be decimals or, with the other separator, thousands.
        Some(_) => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    whole
        .checked_mul(100)?
        .checked_add(hundredths)?
        .checked_mul(unit_size(unit)?)
        .map(|value| value / 100)
}

fn parse_digits(digits: &[u8], max_len: usize) -> Option<u64> {
    if digits.is_empty() || digits.len() > max_len || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// `vssadmin` counts in multiples of 1024 whatever the unit is called. French has "octet"
/// for byte. Units in other scripts are not recognized.
fn unit_size(unit: &[u8]) -> Option<u64> {
    match unit.to_ascii_lowercase().as_slice() {
        b"b" | b"byte" | b"bytes" | b"octets" => Some(1),
        b"kb" | b"ko" => Some(1 << 10),
        b"mb" | b"mo" => Some(1 << 20),
        b"gb" | b"go" => Some(1 << 30),
        b"tb" | b"to" => Some(1 << 40),
        b"pb" | b"po" => Some(1 << 50),
        _ => None,
    }
}

/// Trims spaces, including no-break spaces in UTF-8, the Windows and the DOS code pages.
fn trim_no_break(mut text: &[u8]) -> &[u8] {
    const NO_BREAK: [&[u8]; 4] = [b"\xE2\x80\xAF", b"\xC2\xA0", b"\xA0", b"\xFF"];
    loop {
        text = text.trim_ascii();
        let trimmed = NO_BREAK
            .iter()
            .find_map(|space| text.strip_prefix(*space).or(text.strip_suffix(*space)));
        match trimmed {
            Some(rest) => text = rest,
            None => return text,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // NONE of these fixtures is a capture from a real computer. The English one was
    // written from memory of the output of Windows 10, and the volume GUIDs are made up.
    // The Korean and German labels are our own translations and will differ from the real
    // ones, which does not matter to a parser that ignores words. What the fixtures cannot
    // prove is that real localized output has this structure.

    const GUID: &str = "01234567-89ab-cdef-0123-456789abcdef";
    const OTHER_GUID: &str = "fedcba98-7654-3210-fedc-ba9876543210";

    fn english(used: &str, allocated: &str, maximum: &str) -> String {
        format!(
            "vssadmin 1.1 - Volume Shadow Copy Service administrative command-line tool\r\n\
             (C) Copyright 2001-2013 Microsoft Corp.\r\n\r\n\
             Shadow Copy Storage association\r\n\
             \x20  For volume: (C:)\\\\?\\Volume{{{GUID}}}\\\r\n\
             \x20  Shadow Copy Storage volume: (C:)\\\\?\\Volume{{{GUID}}}\\\r\n\
             \x20  Used Shadow Copy Storage space: {used}\r\n\
             \x20  Allocated Shadow Copy Storage space: {allocated}\r\n\
             \x20  Maximum Shadow Copy Storage space: {maximum}\r\n\r\n"
        )
    }

    fn parse_c(output: impl AsRef<[u8]>) -> Result<ShadowStorage, VssError> {
        parse(
            output.as_ref(),
            DriveLetter::parse("C:").expect("valid drive"),
        )
    }

    /// `hundredths` of a unit in bytes.
    fn bytes(hundredths: u64, unit: u64) -> u64 {
        hundredths * unit / 100
    }

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    #[test]
    fn reads_english_output() {
        let storage = parse_c(english("5.28 GB (1%)", "5.6 GB (1%)", "23.8 GB (5%)"));
        assert_eq!(
            storage.expect("parses"),
            ShadowStorage {
                used: bytes(528, GIB),
                allocated: bytes(560, GIB),
                maximum: Some(bytes(2380, GIB)),
                on_same_volume: true,
            }
        );
        let storage =
            parse_c(english("0 bytes (0%)", "341 MB (0%)", "UNBOUNDED (100%)")).expect("parses");
        assert_eq!((storage.used, storage.allocated), (0, 341 * MIB));
        assert_eq!(storage.maximum, None);
    }

    #[test]
    fn reads_korean_output_in_any_encoding() {
        let text = format!(
            "섀도 복사본 저장소 연결\r\n\
             \x20  볼륨: (C:)\\\\?\\Volume{{{GUID}}}\\\r\n\
             \x20  섀도 복사본 저장소 볼륨: (C:)\\\\?\\Volume{{{GUID}}}\\\r\n\
             \x20  사용된 섀도 복사본 저장소 공간: 0바이트 (0%)\r\n\
             \x20  할당된 섀도 복사본 저장소 공간: 2.25GB(1%)\r\n\
             \x20  최대 섀도 복사본 저장소 공간: 무제한 (100%)\r\n"
        );
        // Code page 949 stores each syllable in two bytes above 0x80 or with a letter as
        // the second byte. Which syllable it is does not matter here.
        let mut cp949 = Vec::new();
        for c in text.chars() {
            if c.is_ascii() {
                cp949.extend(c.to_string().bytes());
            } else {
                cp949.extend(b"\xB9\x41");
            }
        }
        for output in [text.into_bytes(), cp949] {
            let storage = parse_c(output).expect("parses");
            assert_eq!((storage.used, storage.allocated), (0, bytes(225, GIB)));
            assert_eq!(storage.maximum, None);
        }
    }

    #[test]
    fn reads_german_style_output() {
        let text = format!(
            "Schattenkopiespeicherassoziation\r\n\
             \x20  F\u{fc}r Volume: (C:)\\\\?\\Volume{{{GUID}}}\\\r\n\
             \x20  Schattenkopiespeicher-Volume: (C:)\\\\?\\Volume{{{GUID}}}\\\r\n\
             \x20  Verwendeter Speicherbereich: 512 MB (0 %)\r\n\
             \x20  Zugewiesener Speicherbereich: 1,07\u{a0}GB (0 %)\r\n\
             \x20  Maximaler Speicherbereich: 14,6 GB (3 %)\r\n"
        );
        let storage = parse_c(text).expect("parses");
        assert_eq!(storage.used, 512 * MIB);
        assert_eq!(storage.allocated, bytes(107, GIB));
        assert_eq!(storage.maximum, Some(bytes(1460, GIB)));
    }

    #[test]
    fn notices_storage_on_another_volume() {
        let text = english("1 GB (1%)", "2 GB (1%)", "3 GB (1%)").replacen(
            &format!("Storage volume: (C:)\\\\?\\Volume{{{GUID}"),
            &format!("Storage volume: (D:)\\\\?\\Volume{{{OTHER_GUID}"),
            1,
        );
        assert!(!parse_c(text).expect("parses").on_same_volume);
    }

    #[test]
    fn refuses_whatever_is_ambiguous() {
        let good = english("1 GB (1%)", "2 GB (1%)", "3 GB (1%)");
        assert!(parse_c(&good).is_ok());
        let utf16: Vec<u8> = good.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let bad: [(&str, Vec<u8>); 10] = [
            ("empty", Vec::new()),
            (
                "message only",
                b"No items found that satisfy the query.\r\n".to_vec(),
            ),
            ("UTF-16", utf16),
            ("two associations", good.repeat(2).into_bytes()),
            ("other drive", good.replace("(C:)", "(D:)").into_bytes()),
            ("no letter", good.replace("(C:)", "").into_bytes()),
            (
                "cut off",
                good.split("Maximum")
                    .next()
                    .unwrap_or_default()
                    .as_bytes()
                    .to_vec(),
            ),
            (
                "extra line",
                good.replace("   Allocated", "   What\r\n   Allocated")
                    .into_bytes(),
            ),
            ("broken GUID", good.replace("89ab", "89xy").into_bytes()),
            (
                "wrong order",
                english("3 GB (1%)", "2 GB (1%)", "1 GB (1%)").into_bytes(),
            ),
        ];
        for (what, output) in bad {
            assert!(parse_c(output).is_err(), "{what}");
        }
    }

    #[test]
    fn refuses_ambiguous_numbers() {
        for bad in [
            "1.234 GB (1%)",
            "1,234 GB (1%)",
            "1.234,5 GB (1%)",
            "1 023 MB (1%)",
            "-1 GB (1%)",
            "1. GB (1%)",
            ".5 GB (1%)",
            "1 (1%)",
            "0 (1%)",
            "1 \u{413}\u{411} (1%)",
            "99999999999999999999 GB (1%)",
            "1 GB (101%)",
            "1 GB (%)",
            "1 GB",
            "(1%)",
        ] {
            let text = english(bad, "900 GB (1%)", "UNBOUNDED (100%)");
            assert!(parse_c(text).is_err(), "{bad}");
        }
    }

    /// Cutting the output anywhere must neither panic nor give different sizes.
    #[test]
    fn survives_truncation() {
        let whole = english("5.28 GB (1%)", "5.6 GB (1%)", "23.8 GB (5%)").into_bytes();
        let expected = parse_c(&whole).expect("parses");
        for end in 0..whole.len() {
            if let Ok(storage) = parse_c(whole.get(..end).unwrap_or_default()) {
                assert_eq!(storage, expected, "cut at {end}");
            }
        }
    }

    #[test]
    fn errors_do_not_repeat_the_garbled_message() {
        let error = VssError::Failed(PlatformError::Command {
            program: "vssadmin.exe".to_string(),
            status: Some(2),
            output: "\u{fffd}\u{fffd}".to_string(),
        });
        assert_eq!(
            error.to_string(),
            "vssadmin failed with exit code 2; it needs administrator rights, and may also \
             fail when there is no shadow storage"
        );
    }
}
