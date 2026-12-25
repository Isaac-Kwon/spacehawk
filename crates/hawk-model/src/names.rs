//! Conversions between UTF-16 names and the compact form stored in the tree.
//!
//! Windows file names are sequences of 16-bit units and need not be valid UTF-16. The
//! tree stores them as WTF-8: UTF-8 where a lone surrogate is written as the three-byte
//! sequence of its code point. This keeps every name exactly while ordinary names take
//! as little space as UTF-8.

use std::borrow::Cow;

/// The UTF-16 units of a string.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A readable form of a UTF-16 name; lone surrogates become U+FFFD.
pub fn lossy(wide: &[u16]) -> String {
    String::from_utf16_lossy(wide)
}

/// Appends the WTF-8 form of `wide` to `out`.
pub(crate) fn encode_wtf8(wide: &[u16], out: &mut Vec<u8>) {
    let mut utf8 = [0u8; 4];
    for unit in char::decode_utf16(wide.iter().copied()) {
        match unit {
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes()),
            Err(error) => {
                let s = error.unpaired_surrogate();
                // The masks keep each value within one byte.
                out.extend_from_slice(&[
                    0xE0 | (s >> 12) as u8,
                    0x80 | ((s >> 6) & 0x3F) as u8,
                    0x80 | (s & 0x3F) as u8,
                ]);
            }
        }
    }
}

/// The UTF-16 units of bytes written by [`encode_wtf8`].
pub(crate) fn decode_wtf8(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes.iter().copied();
    while let Some(first) = rest.next() {
        let (continuations, initial) = match first {
            0x00..=0x7F => (0, u32::from(first)),
            0x80..=0xDF => (1, u32::from(first & 0x1F)),
            0xE0..=0xEF => (2, u32::from(first & 0x0F)),
            _ => (3, u32::from(first & 0x07)),
        };
        let mut code = initial;
        for _ in 0..continuations {
            let next = rest.next().unwrap_or(0x80);
            code = (code << 6) | u32::from(next & 0x3F);
        }
        match char::from_u32(code) {
            Some(c) => {
                let mut units = [0u16; 2];
                out.extend_from_slice(c.encode_utf16(&mut units));
            }
            // Not a `char`: a lone surrogate, which fits in one unit.
            None => out.push(u16::try_from(code).unwrap_or(0xFFFD)),
        }
    }
    out
}

/// A readable form of WTF-8 bytes; borrows when the name is valid UTF-8.
pub(crate) fn lossy_wtf8(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => Cow::Owned(lossy(&decode_wtf8(bytes))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Rng;

    fn round_trip(name: &[u16]) -> Vec<u8> {
        let mut bytes = Vec::new();
        encode_wtf8(name, &mut bytes);
        assert_eq!(decode_wtf8(&bytes), name, "bytes: {bytes:?}");
        bytes
    }

    #[test]
    fn round_trips_lone_surrogates() {
        assert_eq!(round_trip(&[0xD800]), [0xED, 0xA0, 0x80]);
        assert_eq!(round_trip(&[0xDFFF]), [0xED, 0xBF, 0xBF]);
        round_trip(&[0x61, 0xDC00, 0xD800, 0x62]);
        round_trip(&[0xD800, 0xD800, 0xDC00]);
    }

    #[test]
    fn surrogate_pairs_become_four_byte_utf8() {
        let name = wide("a\u{1F600}한é");
        assert_eq!(round_trip(&name), "a\u{1F600}한é".as_bytes());
    }

    #[test]
    fn round_trips_random_units() {
        let seed = 0x5EED_0001;
        println!("seed: {seed}");
        let mut rng = Rng::new(seed);
        for _ in 0..2000 {
            let name: Vec<u16> = (0..rng.below(20))
                .map(|_| match rng.below(3) {
                    0 => 0xD800 + rng.below(0x800) as u16,
                    1 => rng.below(0x80) as u16,
                    _ => rng.below(0x1_0000) as u16,
                })
                .collect();
            round_trip(&name);
        }
    }

    #[test]
    fn lossy_replaces_each_lone_surrogate_once() {
        let mut bytes = Vec::new();
        encode_wtf8(&[0x61, 0xD800, 0x62], &mut bytes);
        assert_eq!(lossy_wtf8(&bytes), "a\u{FFFD}b");
        assert_eq!(lossy(&[0x61, 0xD800]), "a\u{FFFD}");
    }
}
