//! Colours for file extensions.

/// Colour of files without an extension.
const NO_EXTENSION: [u8; 3] = [150, 150, 150];

/// Returns the red, green and blue colour of an extension (without the dot).
///
/// The result depends only on the text, ignoring case, so it is the same in every run. The
/// hue comes from a hash of the text; a second part of the hash picks one of a few
/// saturation and brightness levels, so that close hues can still be told apart.
pub fn extension_color(extension: &str) -> [u8; 3] {
    if extension.is_empty() {
        return NO_EXTENSION;
    }
    // 64-bit FNV-1a over the lower-cased characters.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for c in extension.chars().flat_map(char::to_lowercase) {
        for byte in u32::from(c).to_le_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    // Multiplying by 2^64 / golden ratio spreads similar hashes over the whole range.
    let mixed = hash.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let hue = ((mixed >> 32) % 1536) as u32;
    let saturation = [150, 190, 120][((mixed >> 16) % 3) as usize];
    let value = [230, 200, 170][((mixed >> 8) % 3) as usize];
    hsv(hue, saturation, value)
}

/// Integer HSV to RGB. `hue` runs over 0..1536 (six sectors of 256 steps), `saturation`
/// and `value` over 0..=255.
fn hsv(hue: u32, saturation: u32, value: u32) -> [u8; 3] {
    let offset = hue % 256;
    let low = value * (255 - saturation) / 255;
    let falling = value * (255 - saturation * offset / 255) / 255;
    let rising = value * (255 - saturation * (255 - offset) / 255) / 255;
    let (r, g, b) = match hue / 256 % 6 {
        0 => (value, rising, low),
        1 => (falling, value, low),
        2 => (low, value, rising),
        3 => (low, falling, value),
        4 => (rising, low, value),
        _ => (value, low, falling),
    };
    [r as u8, g as u8, b as u8]
}
