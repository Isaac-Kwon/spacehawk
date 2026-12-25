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

    /// Machado, Oliveira and Fernandes (2009), severity 1, for linear RGB: none,
    /// protanopia, deuteranopia, tritanopia.
    const VISION: [[[f64; 3]; 3]; 4] = [
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        [
            [0.152286, 1.052583, -0.204868],
            [0.114503, 0.786281, 0.099216],
            [-0.003882, -0.048116, 1.051998],
        ],
        [
            [0.367322, 0.860646, -0.227968],
            [0.280085, 0.672501, 0.047413],
            [-0.011820, 0.042940, 0.968881],
        ],
        [
            [1.255528, -0.076749, -0.178779],
            [-0.078411, 0.930809, 0.147602],
            [0.004733, 0.691367, 0.303900],
        ],
    ];

    fn times(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
        m.map(|row| row.iter().zip(v).map(|(a, b)| a * b).sum())
    }

    /// CIELAB of a colour as seen with the given kind of vision.
    fn lab(color: [u8; 3], vision: &[[f64; 3]; 3]) -> [f64; 3] {
        let linear = color.map(|c| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        let seen = times(vision, linear).map(|c| c.clamp(0.0, 1.0));
        let xyz = times(
            &[
                [0.4124 / 0.95047, 0.3576 / 0.95047, 0.1805 / 0.95047],
                [0.2126, 0.7152, 0.0722],
                [0.0193 / 1.08883, 0.1192 / 1.08883, 0.9505 / 1.08883],
            ],
            seen,
        );
        let [x, y, z] = xyz.map(|t| {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        });
        [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
    }

    #[test]
    fn common_types_differ_for_every_kind_of_vision() {
        for vision in &VISION {
            for (index, (a, names)) in KINDS.iter().enumerate() {
                for (b, others) in &KINDS[index + 1..] {
                    let (p, q) = (lab(*a, vision), lab(*b, vision));
                    let distance = p.iter().zip(q).map(|(p, q)| (p - q).powi(2)).sum::<f64>();
                    // About 2.3 is the smallest difference people notice.
                    assert!(distance.sqrt() > 15.0, "{names:?} and {others:?}");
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
