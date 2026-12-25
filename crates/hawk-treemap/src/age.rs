//! Colours for the time since a file was modified.

/// Colour of a file whose modification time is unknown.
const UNKNOWN: [u8; 3] = [150, 150, 150];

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
    pub fn of(_modified: u64, _now: u64) -> Self {
        Self::Unknown
    }

    /// Red, green and blue.
    pub fn color(self) -> [u8; 3] {
        UNKNOWN
    }
}
