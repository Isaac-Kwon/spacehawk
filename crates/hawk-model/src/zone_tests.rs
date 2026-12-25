use super::*;
use crate::format::{filetime_iso8601, filetime_utc};
use crate::synth::Rng;

const HOUR: u64 = 60 * MINUTE;

fn iso(ticks: u64) -> String {
    filetime_iso8601(ticks).expect("a time")
}

/// Midnight of a day in ticks since 1601-01-01.
fn day(year: u64, month: u64, day: u64) -> u64 {
    let text = format!("{year:04}-{month:02}-{day:02} 00:00 UTC");
    let (mut low, mut high) = (FIRST_DAY, LAST_DAY);
    while low < high {
        let middle = (low + high) / 2;
        // These texts have the same order as the times.
        if filetime_utc(middle * DAY) < text {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    assert_eq!(filetime_utc(low * DAY), text);
    low * DAY
}

/// The first tick of the last Sunday of a month with 31 days.
fn last_sunday(year: u64, month: u64) -> u64 {
    let last = day(year, month, 31);
    // 1601-01-01 was a Monday.
    last - (last / DAY + 1) % 7 * DAY
}

/// A zone given by its changes.
fn made_up(first: i32, changes: &[(u64, i32)]) -> TimeZone {
    TimeZone {
        first,
        changes: changes.to_vec(),
    }
}

/// Central Europe: one hour, and two from 01:00 UTC on the last Sunday of March until
/// 01:00 UTC on the last Sunday of October.
fn berlin() -> TimeZone {
    let changes: Vec<(u64, i32)> = (1981..=2040)
        .flat_map(|year| {
            [
                (last_sunday(year, 3) + HOUR, 120),
                (last_sunday(year, 10) + HOUR, 60),
            ]
        })
        .collect();
    made_up(60, &changes)
}

fn find(zone: &TimeZone) -> (Option<TimeZone>, usize) {
    let mut calls = 0;
    let found = TimeZone::find(|at| {
        calls += 1;
        assert_eq!(at % MINUTE, 0);
        Some(zone.offset_at(at))
    });
    (found, calls)
}

#[test]
fn the_range_is_what_it_says() {
    assert_eq!(iso(FIRST_DAY * DAY), "1980-01-01T00:00:00Z");
    assert_eq!(iso(LAST_DAY * DAY), "2041-01-01T00:00:00Z");
}

#[test]
fn finds_a_zone_without_changes() {
    // Korea, India, Nepal, the Marquesas, and the ends of the world.
    for offset in [540, 330, 345, -570, 840, -720, 0] {
        let zone = made_up(offset, &[]);
        let (found, calls) = find(&zone);
        assert_eq!(found.as_ref(), Some(&zone));
        assert!(calls < 3300, "{calls} calls");
    }
}

#[test]
fn finds_daylight_saving_time_to_the_minute() {
    let zone = berlin();
    let (found, calls) = find(&zone);
    let found = found.expect("a zone");
    assert_eq!(found, zone);
    assert!(calls < 5500, "{calls} calls");

    let show = |ticks| filetime_utc(found.to_local(ticks));
    let spring = last_sunday(2025, 3) + HOUR;
    assert_eq!(iso(spring), "2025-03-30T01:00:00Z");
    assert_eq!(show(spring - 1), "2025-03-30 01:59 UTC");
    assert_eq!(show(spring), "2025-03-30 03:00 UTC");
    let autumn = last_sunday(2025, 10) + HOUR;
    assert_eq!(iso(autumn), "2025-10-26T01:00:00Z");
    assert_eq!(show(autumn - 1), "2025-10-26 02:59 UTC");
    assert_eq!(show(autumn), "2025-10-26 02:00 UTC");
}

#[test]
fn finds_changes_close_together() {
    let start = day(2010, 6, 1);
    let zone = made_up(
        0,
        &[
            (start + 5 * MINUTE, 60),
            (start + 6 * MINUTE, 30),
            (start + 2 * DAY, 45),
        ],
    );
    assert_eq!(find(&zone).0, Some(zone));
}

#[test]
fn finds_random_zones() {
    let seed = 0x5EED_0021;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    for _ in 0..50 {
        let mut offset = 0;
        let mut at = FIRST_DAY * DAY;
        let mut changes = Vec::new();
        for _ in 0..rng.below(60) {
            at += STEP + (1 + rng.below(300 * 24 * 60)) * MINUTE;
            if at >= LAST_DAY * DAY {
                break;
            }
            let next = i32::try_from(rng.below(1561)).expect("small") - 720;
            if next != offset {
                changes.push((at, next));
                offset = next;
            }
        }
        let zone = made_up(0, &changes);
        assert_eq!(find(&zone).0, Some(zone.clone()));
        check_edges(&zone, &mut rng);
    }
    check_edges(&berlin(), &mut rng);
}

/// Compares `first_at` and `last_at` with what they promise.
fn check_edges(zone: &TimeZone, rng: &mut Rng) {
    for _ in 0..50 {
        // Mostly close to a change, where it is difficult.
        let count = u64::try_from(zone.changes.len()).expect("small");
        let index = usize::try_from(rng.below(count + 1)).expect("small");
        let base = zone.changes.get(index).map_or(day(2020, 5, 5), |c| c.0);
        let local = zone.to_local(base - DAY + rng.below(2 * DAY));
        let (first, last) = (zone.first_at(local), zone.last_at(local));
        assert!(zone.to_local(first) >= local);
        assert!(zone.to_local(first - 1) < local);
        assert!(zone.to_local(last) <= local);
        assert!(zone.to_local(last + 1) > local);
        for _ in 0..20 {
            let at = base - 2 * DAY + rng.below(4 * DAY);
            assert!(at >= first || zone.to_local(at) < local);
            assert!(at <= last || zone.to_local(at) > local);
        }
    }
}

#[test]
fn nonsense_ends_the_search() {
    let start = FIRST_DAY * DAY;
    assert_eq!(TimeZone::find(|_| None), None);
    assert_eq!(TimeZone::find(|_| Some(i32::MIN)), None);
    assert_eq!(TimeZone::find(|_| Some(MAX_OFFSET + 1)), None);
    // Fails later.
    assert_eq!(
        TimeZone::find(|at| (at < start + 99 * DAY).then_some(0)),
        None
    );

    // An offset that is different at every call, and one that is random.
    let seed = 0x5EED_0022;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    for bound in [0, 2, 1000] {
        let mut calls = 0;
        let found = TimeZone::find(|_| {
            calls += 1;
            let random = i32::try_from(rng.below(bound)).expect("small");
            Some(if bound == 0 { calls % 1440 } else { random })
        });
        assert_eq!(found, None);
        assert!(calls <= 18_000, "{calls} calls");
    }
}

#[test]
fn converts_back() {
    let korea = made_up(540, &[]);
    let midnight = day(2025, 2, 1);
    assert_eq!(iso(korea.first_at(midnight)), "2025-01-31T15:00:00Z");
    assert_eq!(korea.last_at(midnight), korea.first_at(midnight));
    let india = made_up(330, &[]);
    assert_eq!(iso(india.first_at(midnight)), "2025-01-31T18:30:00Z");

    let berlin = berlin();
    // 02:30 is skipped in spring and exists twice in autumn.
    let skipped = last_sunday(2025, 3) + 2 * HOUR + 30 * MINUTE;
    assert_eq!(iso(berlin.first_at(skipped)), "2025-03-30T01:00:00Z");
    assert_eq!(berlin.last_at(skipped), berlin.first_at(skipped) - 1);
    let twice = last_sunday(2025, 10) + 2 * HOUR + 30 * MINUTE;
    assert_eq!(iso(berlin.first_at(twice)), "2025-10-26T00:30:00Z");
    assert_eq!(iso(berlin.last_at(twice)), "2025-10-26T01:30:00Z");
}

#[test]
fn days_that_begin_late_or_are_left_out() {
    // Clocks go from 00:00 to 01:00: the day begins with the change.
    let change = day(2018, 11, 4) + 3 * HOUR;
    let brazil = made_up(-180, &[(change, -120)]);
    assert_eq!(brazil.first_at(day(2018, 11, 4)), change);
    assert_eq!(brazil.last_at(day(2018, 11, 4) - 1), change - 1);

    // Samoa crossed the date line and had no 2011-12-30: nothing lies in that day.
    let change = day(2011, 12, 30) + 10 * HOUR;
    let samoa = made_up(-600, &[(change, 840)]);
    let left_out = day(2011, 12, 30);
    assert_eq!(samoa.first_at(left_out), change);
    assert_eq!(samoa.last_at(left_out + DAY - 1), change - 1);
}

#[test]
fn the_ends_of_time_do_not_overflow() {
    for offset in [MAX_OFFSET, -MAX_OFFSET, 0] {
        let zone = made_up(offset, &[]);
        assert_eq!(zone.to_local(0), 0);
        for ticks in [1, u64::MAX] {
            assert!(zone.to_local(ticks) > 0);
            zone.first_at(ticks);
            zone.last_at(ticks);
        }
    }
    let utc = TimeZone::UTC;
    for ticks in [0, 1, u64::MAX] {
        assert_eq!(utc.to_local(ticks), ticks);
        assert_eq!((utc.first_at(ticks), utc.last_at(ticks)), (ticks, ticks));
    }
}
