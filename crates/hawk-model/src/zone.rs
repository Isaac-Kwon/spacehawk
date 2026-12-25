//! Converting between UTC and local time.
//!
//! The standard library knows no time zones, and asking Windows for every row of a list is
//! slow. [`TimeZone::find`] therefore asks once for the moments at which the offset to UTC
//! changes; afterwards every conversion is a search in a short list.

/// FILETIME ticks (100 ns) in a minute.
const MINUTE: u64 = 600_000_000;
const DAY: u64 = 24 * 60 * MINUTE;
/// 1980-01-01 and 2041-01-01 in days since 1601-01-01.
const FIRST_DAY: u64 = 138_426;
const LAST_DAY: u64 = 160_707;
/// How far apart the offset is sampled. The shortest real period between two changes,
/// Ramadan in Morocco, is about four times as long.
const STEP: u64 = 7 * DAY;
/// No place is further from UTC than 14 hours, so more than a day is nonsense.
const MAX_OFFSET: i32 = 24 * 60;
/// Real zones have at most four changes in a year.
const MAX_CHANGES: usize = 1000;

/// The offsets of a time zone to UTC over the years. Before the first and after the last
/// known change the offset is constant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeZone {
    /// Minutes that local time is ahead of UTC before the first change.
    first: i32,
    /// The changes as FILETIME ticks in UTC with the offset from then on, ascending.
    changes: Vec<(u64, i32)>,
}

impl TimeZone {
    /// UTC itself.
    pub const UTC: Self = Self {
        first: 0,
        changes: Vec::new(),
    };

    /// Finds the changes from 1980 to 2040. `offset_at` gives the minutes that local time
    /// is ahead of UTC at a moment in FILETIME ticks, always at a whole minute.
    ///
    /// `None` if `offset_at` fails or its answers cannot be those of a time zone. It is
    /// called about 5000 times for a zone with daylight saving time and never more than
    /// 18 000 times, whatever it answers. Two changes within a week that cancel each other
    /// out can be missed.
    pub fn find(mut offset_at: impl FnMut(u64) -> Option<i32>) -> Option<Self> {
        let mut ask = |at: u64| {
            let offset = offset_at(at)?;
            (offset.unsigned_abs() <= MAX_OFFSET.unsigned_abs()).then_some(offset)
        };
        let end = LAST_DAY * DAY;
        let mut at = FIRST_DAY * DAY;
        let first = ask(at)?;
        let mut current = first;
        let mut changes = Vec::new();
        while at < end {
            let next = at + STEP;
            let wanted = ask(next)?;
            // More than one change can lie in between. Each round moves `at` forward by at
            // least a minute.
            while current != wanted {
                // `current` still holds at `low`, and no longer at `high`.
                let (mut low, mut high, mut changed) = (at, next, wanted);
                while high - low > MINUTE {
                    let middle = low + (high - low) / MINUTE / 2 * MINUTE;
                    let offset = ask(middle)?;
                    if offset == current {
                        low = middle;
                    } else {
                        (high, changed) = (middle, offset);
                    }
                }
                if changes.len() == MAX_CHANGES {
                    return None;
                }
                changes.push((high, changed));
                (at, current) = (high, changed);
            }
            at = next;
        }
        Some(Self { first, changes })
    }

    /// The minutes that local time is ahead of UTC at a moment in FILETIME ticks.
    pub fn offset_at(&self, ticks: u64) -> i32 {
        let known = self.changes.partition_point(|&(from, _)| from <= ticks);
        known
            .checked_sub(1)
            .and_then(|index| self.changes.get(index))
            .map_or(self.first, |&(_, offset)| offset)
    }

    /// Local time in ticks since 1601-01-01 00:00 local time, for a formatter such as
    /// [`filetime_utc`](crate::format::filetime_utc). 0 means unknown and stays 0; a time
    /// that would be before 1601 becomes the first tick.
    pub fn to_local(&self, ticks: u64) -> u64 {
        if ticks == 0 {
            return 0;
        }
        clamp(i128::from(ticks) + shift(self.offset_at(ticks))).max(1)
    }

    /// The first moment, in UTC, at which local clocks show `local` or later.
    ///
    /// Of a local time that exists twice this is the earlier one, and for one that is
    /// skipped it is the moment of the change.
    pub fn first_at(&self, local: u64) -> u64 {
        for (from, to, offset) in self.periods() {
            let at = clamp(i128::from(local) - shift(offset)).max(from);
            if at <= to {
                return at;
            }
        }
        u64::MAX
    }

    /// The last moment, in UTC, at which local clocks show `local` or earlier.
    ///
    /// Of a local time that exists twice this is the later one, and for one that is skipped
    /// it is the last tick before the change.
    pub fn last_at(&self, local: u64) -> u64 {
        for (from, to, offset) in self.periods().rev() {
            let at = i128::from(local) - shift(offset);
            if at >= i128::from(from) {
                return clamp(at).min(to);
            }
        }
        0
    }

    /// First tick, last tick and offset of every period with one offset.
    fn periods(&self) -> impl DoubleEndedIterator<Item = (u64, u64, i32)> + '_ {
        (0..=self.changes.len()).map(|index| {
            let (from, offset) = index
                .checked_sub(1)
                .and_then(|before| self.changes.get(before))
                .map_or((0, self.first), |&change| change);
            let next = self.changes.get(index);
            (from, next.map_or(u64::MAX, |&(next, _)| next - 1), offset)
        })
    }
}

fn shift(minutes: i32) -> i128 {
    i128::from(minutes) * i128::from(MINUTE)
}

fn clamp(ticks: i128) -> u64 {
    u64::try_from(ticks.max(0)).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "zone_tests.rs"]
mod tests;
