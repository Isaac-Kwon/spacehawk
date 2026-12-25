//! The offset of local time to UTC, as Windows knows it.

use crate::error::PlatformError;

/// FILETIME ticks (100 ns) in a minute.
const MINUTE: u64 = 600_000_000;

/// Asks Windows for the local time of any moment.
///
/// Create and use it on a thread without a user interface: the first call may set up COM.
/// It keeps the time zone that was set when it was created. On platforms other than
/// Windows creating it returns [`PlatformError::Unsupported`].
pub struct LocalClock(imp::Clock);

impl LocalClock {
    /// A clock for the time zone of the computer.
    pub fn new() -> Result<Self, PlatformError> {
        imp::Clock::new(None).map(Self)
    }

    /// The minutes that local time is ahead of UTC at a moment in FILETIME ticks.
    pub fn offset_at(&self, ticks: u64) -> Result<i32, PlatformError> {
        let (weekday, hour, minute) = self.0.read(ticks)?;
        offset(ticks, weekday, hour, minute).ok_or_else(|| {
            PlatformError::Malformed(format!(
                "local time of {ticks} is weekday {weekday}, {hour}:{minute}"
            ))
        })
    }
}

/// The offset in minutes, given what local clocks show at `ticks`. The day of the week
/// (Sunday is 0) is enough to tell the day, because no place is more than a day from UTC.
fn offset(ticks: u64, weekday: i32, hour: i32, minute: i32) -> Option<i32> {
    if !(0..7).contains(&weekday) || !(0..24).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    // 1601-01-01 was a Monday.
    let minutes = ticks / MINUTE;
    let utc_weekday = i32::try_from((minutes / 1440 + 1) % 7).ok()?;
    let utc_minute = i32::try_from(minutes % 1440).ok()?;
    let days = match (weekday - utc_weekday).rem_euclid(7) {
        0 => 0,
        1 => 1,
        6 => -1,
        _ => return None,
    };
    Some(days * 1440 + hour * 60 + minute - utc_minute)
}

#[cfg(windows)]
mod imp {
    use windows::Foundation::DateTime;
    use windows::Globalization::{Calendar, CalendarIdentifiers, ClockIdentifiers};
    use windows::core::HSTRING;

    use crate::error::PlatformError;

    fn failed(error: windows::core::Error) -> PlatformError {
        PlatformError::WinRt {
            code: error.code().0,
            message: error.message(),
        }
    }

    pub struct Clock(Calendar);

    impl Clock {
        /// `zone` is an IANA name such as `Europe/Berlin`; `None` means the computer's.
        pub fn new(zone: Option<&str>) -> Result<Self, PlatformError> {
            let create = || {
                let calendar = Calendar::new()?;
                // The user may have chosen another calendar or a 12-hour clock.
                calendar.ChangeCalendarSystem(&CalendarIdentifiers::Gregorian()?)?;
                calendar.ChangeClock(&ClockIdentifiers::TwentyFourHour()?)?;
                if let Some(zone) = zone {
                    calendar.ChangeTimeZone(&HSTRING::from(zone))?;
                }
                Ok(calendar)
            };
            create().map(Self).map_err(failed)
        }

        /// Day of the week (Sunday is 0), hour and minute.
        pub fn read(&self, ticks: u64) -> Result<(i32, i32, i32), PlatformError> {
            let ticks = i64::try_from(ticks)
                .map_err(|_| PlatformError::InvalidInput("time out of range".to_string()))?;
            let read = || {
                let calendar = &self.0;
                calendar.SetDateTime(DateTime::from_ticks(ticks))?;
                let weekday = calendar.DayOfWeek()?.0;
                Ok((weekday, calendar.Hour()?, calendar.Minute()?))
            };
            read().map_err(failed)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::error::PlatformError;

    pub struct Clock;

    impl Clock {
        pub fn new(_zone: Option<&str>) -> Result<Self, PlatformError> {
            Err(PlatformError::Unsupported)
        }

        pub fn read(&self, _ticks: u64) -> Result<(i32, i32, i32), PlatformError> {
            Err(PlatformError::Unsupported)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-25 10:04 UTC, a Friday.
    const FRIDAY: u64 = 13_442_666_640 * 10_000_000;

    #[test]
    fn tells_the_offset_from_the_clock() {
        assert_eq!(offset(FRIDAY, 5, 10, 4), Some(0));
        assert_eq!(offset(FRIDAY, 5, 19, 4), Some(540));
        assert_eq!(offset(FRIDAY, 5, 15, 34), Some(330));
        assert_eq!(offset(FRIDAY, 6, 0, 4), Some(840));
        assert_eq!(offset(FRIDAY, 4, 23, 4), Some(-660));
        // From Saturday to Sunday and back.
        let day = 1440 * MINUTE;
        assert_eq!(offset(FRIDAY + day, 0, 0, 4), Some(840));
        assert_eq!(offset(FRIDAY + 2 * day, 6, 23, 4), Some(-660));
    }

    #[test]
    fn refuses_impossible_clocks() {
        for (weekday, hour, minute) in [(1, 10, 4), (7, 10, 4), (-1, 0, 0), (5, 24, 0), (5, 0, 60)]
        {
            assert_eq!(offset(FRIDAY, weekday, hour, minute), None);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_knows_time_zones() {
        let at = |zone: &str, ticks: u64| {
            let clock = LocalClock(imp::Clock::new(Some(zone)).expect("a zone"));
            clock.offset_at(ticks).expect("an offset")
        };
        let summer = FRIDAY - 180 * 1440 * MINUTE;
        assert_eq!(at("Asia/Seoul", FRIDAY), 540);
        assert_eq!(at("Asia/Seoul", summer), 540);
        assert_eq!(at("Asia/Kolkata", FRIDAY), 330);
        assert_eq!(at("Europe/Berlin", FRIDAY), 60);
        assert_eq!(at("Europe/Berlin", summer), 120);
        assert_eq!(at("America/New_York", FRIDAY), -300);
        assert_eq!(at("America/New_York", summer), -240);
        // Whatever the zone of this computer is.
        let clock = LocalClock::new().expect("a clock");
        clock.offset_at(FRIDAY).expect("an offset");
    }

    #[cfg(not(windows))]
    #[test]
    fn is_unsupported_elsewhere() {
        assert!(matches!(LocalClock::new(), Err(PlatformError::Unsupported)));
    }
}
