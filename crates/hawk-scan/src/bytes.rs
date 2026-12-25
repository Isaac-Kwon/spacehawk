//! Bounds-checked little-endian readers for on-disk structures.
//!
//! All parsing of on-disk data goes through these functions. Offsets and lengths often
//! come from the disk itself, so every function returns `None`, and never panics, when
//! the requested range is not completely inside the buffer.

/// The `len` bytes starting at `offset`.
pub fn slice_at(buf: &[u8], offset: usize, len: usize) -> Option<&[u8]> {
    // A plain `offset + len` could overflow for a hostile offset.
    buf.get(offset..offset.checked_add(len)?)
}

/// The byte at `offset`.
pub fn u8_at(buf: &[u8], offset: usize) -> Option<u8> {
    buf.get(offset).copied()
}

/// The little-endian `u16` at `offset`.
pub fn le_u16_at(buf: &[u8], offset: usize) -> Option<u16> {
    array_at(buf, offset).map(u16::from_le_bytes)
}

/// The little-endian `u32` at `offset`.
pub fn le_u32_at(buf: &[u8], offset: usize) -> Option<u32> {
    array_at(buf, offset).map(u32::from_le_bytes)
}

/// The little-endian `u64` at `offset`.
pub fn le_u64_at(buf: &[u8], offset: usize) -> Option<u64> {
    array_at(buf, offset).map(u64::from_le_bytes)
}

/// The `N` bytes starting at `offset`, as an array.
pub(crate) fn array_at<const N: usize>(buf: &[u8], offset: usize) -> Option<[u8; N]> {
    <[u8; N]>::try_from(slice_at(buf, offset, N)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUF: [u8; 8] = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];

    #[test]
    fn reads_little_endian_values() {
        assert_eq!(u8_at(&BUF, 0), Some(0x01));
        assert_eq!(le_u16_at(&BUF, 0), Some(0x0201));
        assert_eq!(le_u32_at(&BUF, 0), Some(0x0403_0201));
        assert_eq!(le_u64_at(&BUF, 0), Some(0x0807_0605_0403_0201));
    }

    #[test]
    fn reads_up_to_the_last_byte_and_no_further() {
        assert_eq!(u8_at(&BUF, 7), Some(0x08));
        assert_eq!(u8_at(&BUF, 8), None);
        assert_eq!(le_u16_at(&BUF, 6), Some(0x0807));
        assert_eq!(le_u16_at(&BUF, 7), None);
        assert_eq!(le_u32_at(&BUF, 4), Some(0x0807_0605));
        assert_eq!(le_u32_at(&BUF, 5), None);
        assert_eq!(le_u64_at(&BUF, 1), None);
        assert_eq!(slice_at(&BUF, 6, 2), Some(&BUF[6..]));
        assert_eq!(slice_at(&BUF, 6, 3), None);
        assert_eq!(slice_at(&BUF, 8, 0), Some(&BUF[8..]));
        assert_eq!(slice_at(&BUF, 9, 0), None);
    }

    #[test]
    fn empty_buffer_has_nothing_to_read() {
        assert_eq!(u8_at(&[], 0), None);
        assert_eq!(le_u16_at(&[], 0), None);
        assert_eq!(le_u32_at(&[], 0), None);
        assert_eq!(le_u64_at(&[], 0), None);
    }

    #[test]
    fn huge_offsets_and_lengths_do_not_overflow() {
        for offset in [usize::MAX, usize::MAX - 1, usize::MAX - 7] {
            assert_eq!(u8_at(&BUF, offset), None);
            assert_eq!(le_u16_at(&BUF, offset), None);
            assert_eq!(le_u32_at(&BUF, offset), None);
            assert_eq!(le_u64_at(&BUF, offset), None);
            assert_eq!(slice_at(&BUF, offset, 8), None);
        }
        assert_eq!(slice_at(&BUF, 1, usize::MAX), None);
        assert_eq!(slice_at(&BUF, usize::MAX, usize::MAX), None);
    }
}
