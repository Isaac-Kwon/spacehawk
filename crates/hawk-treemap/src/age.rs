//! Colours for the time since a file was modified.

/// Colour of a file whose modification time is unknown.
const UNKNOWN: [u8; 3] = [150, 150, 150];

/// FILETIME ticks of 100 ns in a day of 86400 s.
const TICKS_PER_DAY: u64 = 864_000_000_000;

/// How long ago a file was modified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgeBand {
    /// Less than 30 days, or in the future.
    Month,
    /// Less than 182 days.
    HalfYear,
    /// Less than 365 days.
    Year,
    /// Less than 730 days.
    TwoYears,
    Older,
    Unknown,
}

impl AgeBand {
    /// Every band, for a legend.
    pub const ALL: [Self; 6] = [
        Self::Month,
        Self::HalfYear,
        Self::Year,
        Self::TwoYears,
        Self::Older,
        Self::Unknown,
    ];

    /// The band of a modification time, both in FILETIME ticks; 0 is unknown.
    pub fn of(modified: u64, now: u64) -> Self {
        if modified == 0 {
            return Self::Unknown;
        }
        match now.saturating_sub(modified) / TICKS_PER_DAY {
            0..30 => Self::Month,
            30..182 => Self::HalfYear,
            182..365 => Self::Year,
            365..730 => Self::TwoYears,
            _ => Self::Older,
        }
    }

    /// Red, green and blue.
    ///
    /// The known bands go from light to dark, so their order shows without hue too. The
    /// colours come from a search for the largest distance between the bands, to the greys
    /// of folders and unknown times and to the backgrounds of both themes, with normal
    /// vision and simulated protanopia, deuteranopia and tritanopia, also where the
    /// cushions shade them. The tests below check the result.
    pub fn color(self) -> [u8; 3] {
        match self {
            Self::Month => [244, 208, 162],
            Self::HalfYear => [244, 162, 5],
            Self::Year => [230, 88, 62],
            Self::TwoYears => [137, 60, 147],
            Self::Older => [33, 0, 150],
            Self::Unknown => UNKNOWN,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::FOLDER;
    use crate::vision::{VISION, distance, lab};

    const KNOWN: [AgeBand; 5] = [
        AgeBand::Month,
        AgeBand::HalfYear,
        AgeBand::Year,
        AgeBand::TwoYears,
        AgeBand::Older,
    ];
    /// Light on a cushion: from full down to the ambient light of the renderer. Most
    /// pixels of a map have less than 0.7 of the full light.
    const SHADES: [f64; 6] = [1.0, 0.85, 0.7, 0.55, 0.45, 96.0 / 255.0];

    fn shaded(color: [u8; 3], light: f64) -> [u8; 3] {
        color.map(|c| (f64::from(c) * light) as u8)
    }

    #[test]
    fn bands_begin_exactly_at_their_day() {
        let now = 1000 * TICKS_PER_DAY;
        let starts = [
            (30, AgeBand::Month, AgeBand::HalfYear),
            (182, AgeBand::HalfYear, AgeBand::Year),
            (365, AgeBand::Year, AgeBand::TwoYears),
            (730, AgeBand::TwoYears, AgeBand::Older),
        ];
        for (days, before, from) in starts {
            let start = now - days * TICKS_PER_DAY;
            assert_eq!(AgeBand::of(start + 1, now), before, "{days} days");
            assert_eq!(AgeBand::of(start, now), from, "{days} days");
        }
        assert_eq!(AgeBand::of(now, now), AgeBand::Month);
        assert_eq!(AgeBand::of(1, now), AgeBand::Older);
    }

    #[test]
    fn future_times_are_recent_and_zero_is_unknown() {
        assert_eq!(AgeBand::of(6, 5), AgeBand::Month);
        assert_eq!(AgeBand::of(u64::MAX, 0), AgeBand::Month);
        assert_eq!(AgeBand::of(1, u64::MAX), AgeBand::Older);
        for now in [0, 5, u64::MAX] {
            assert_eq!(AgeBand::of(0, now), AgeBand::Unknown);
        }
    }

    #[test]
    fn older_bands_are_darker_for_every_kind_of_vision() {
        for vision in &VISION {
            for light in SHADES {
                let lightness = KNOWN.map(|band| lab(shaded(band.color(), light), vision)[0]);
                for (pair, bands) in lightness.windows(2).zip(KNOWN.windows(2)) {
                    assert!(pair[0] - pair[1] > 4.0, "{bands:?} at {light}: {pair:?}");
                }
            }
        }
    }

    #[test]
    fn bands_and_greys_differ_for_every_kind_of_vision_and_shade() {
        let greys = [UNKNOWN, FOLDER];
        for vision in &VISION {
            for (index, band) in KNOWN.iter().enumerate() {
                let later = KNOWN[index + 1..].iter().map(|other| other.color());
                for other in later.chain(greys) {
                    for a in SHADES {
                        for b in SHADES {
                            let (p, q) = (shaded(band.color(), a), shaded(other, b));
                            // Equal light, and any two different ones.
                            let least = if a == b { 14.0 } else { 9.0 };
                            let apart = distance(p, q, vision);
                            assert!(apart > least, "{band:?} {a}, {other:?} {b}: {apart}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bands_differ_from_the_background_of_both_themes() {
        for vision in &VISION {
            for band in KNOWN {
                for background in [[32; 3], [243; 3]] {
                    let apart = distance(band.color(), background, vision);
                    assert!(apart > 20.0, "{band:?} on {background:?}: {apart}");
                }
            }
        }
    }
}
