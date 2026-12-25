//! Colours for file extensions.

/// Colour of files without an extension.
const NO_EXTENSION: [u8; 3] = [150, 150, 150];

/// Colours of the usual big consumers of disk space, by kind of file. The first eight come
/// from the colour sets of Okabe and Ito and of Paul Tol; the others were chosen for the
/// largest distance under simulated protanopia, deuteranopia and tritanopia.
const KINDS: [([u8; 3], &[&str]); 14] = [
    ([0x56, 0xB4, 0xE9], &["dll", "sys", "ocx", "mui", "so"]),
    ([0x00, 0x72, 0xB2], &["exe", "msi", "msix", "appx"]),
    (
        [0xD5, 0x5E, 0x00],
        &["vhdx", "vhd", "avhdx", "vmdk", "vdi", "qcow2"],
    ),
    ([0xCC, 0x79, 0xA7], &["mp4", "mov", "m4v", "webm"]),
    ([0xE6, 0x9F, 0x00], &["jpg", "jpeg", "heic", "gif"]),
    ([0xF0, 0xE4, 0x42], &["png", "bmp", "tif", "tiff", "psd"]),
    (
        [0x00, 0x9E, 0x73],
        &["zip", "7z", "rar", "gz", "xz", "zst", "cab"],
    ),
    ([0x33, 0x22, 0x88], &["js", "ts", "jsx", "tsx", "map"]),
    ([0x96, 0xF0, 0xB4], &["iso", "img", "wim", "esd"]),
    ([0x88, 0x22, 0x55], &["mkv", "avi", "wmv"]),
    ([0x96, 0xB4, 0x5A], &["txt", "log", "md", "csv"]),
    ([0xD2, 0xF0, 0xF0], &["pdf", "docx", "xlsx", "pptx"]),
    ([0x96, 0x78, 0xF0], &["rs", "rlib", "rmeta", "pdb", "lib"]),
    ([0x96, 0x3C, 0xF0], &["json", "xml", "yaml", "toml"]),
];

/// Returns the red, green and blue colour of an extension (without the dot).
///
/// The result depends only on the text, ignoring case, so it is the same in every run.
/// Common extensions have fixed colours that stay apart for colour-blind users; files of
/// one kind share a colour. Any other extension gets a lighter or darker shade of one of
/// these. There are far more extensions than colours that can be told apart, so always
/// show the extension as text too.
pub fn extension_color(extension: &str) -> [u8; 3] {
    if extension.is_empty() {
        return NO_EXTENSION;
    }
    let lower: String = extension.chars().flat_map(char::to_lowercase).collect();
    for (color, extensions) in KINDS {
        if extensions.contains(&lower.as_str()) {
            return color;
        }
    }
    // 64-bit FNV-1a; the multiplication by 2^64 / golden ratio spreads similar hashes.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in lower.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mixed = hash.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32;
    let kind = usize::try_from(mixed % KINDS.len() as u64).unwrap_or(0);
    let base = KINDS.get(kind).map_or(NO_EXTENSION, |(color, _)| *color);
    if (mixed >> 16).is_multiple_of(2) {
        base.map(|c| (u16::from(c) * 7 / 10) as u8)
    } else {
        base.map(|c| (u16::from(c) + (255 - u16::from(c)) * 4 / 10) as u8)
    }
}

/// The extension of a file name in the form of `hawk_model::ExtensionStat`: lower case,
/// without the dot, empty if there is none. A leading dot does not begin an extension.
pub fn extension_of(name: &str) -> String {
    raw_extension(name)
        .chars()
        .flat_map(char::to_lowercase)
        .collect()
}

/// The extension as it is written.
pub(crate) fn raw_extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.get(dot + 1..).unwrap_or_default(),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vision::{VISION, distance};

    #[test]
    fn common_types_differ_for_every_kind_of_vision() {
        for vision in &VISION {
            for (index, (a, names)) in KINDS.iter().enumerate() {
                for (b, others) in &KINDS[index + 1..] {
                    let apart = distance(*a, *b, vision);
                    assert!(apart > 15.0, "{names:?} and {others:?}");
                }
            }
        }
    }

    #[test]
    fn finds_extensions_like_the_model() {
        assert_eq!(extension_of("A.TAR.GZ"), "gz");
        assert_eq!(extension_of(".gitignore"), "");
        assert_eq!(extension_of("name."), "");
        assert_eq!(extension_of("사진.JPG"), "jpg");
    }
}
