//! Capacity and free space through the WinRT properties.

use std::time::Instant;

use hawk_platform::{DriveLetter, winrt};

use crate::report::{Report, Verdict};

pub(super) fn run(drive: DriveLetter, report: &mut Report) -> Verdict {
    report.add("drive", drive);
    let started = Instant::now();
    let space = winrt::volume_space(&drive.root());
    let elapsed = started.elapsed().as_micros();
    let (capacity, free) = match space {
        Ok(space) => space,
        Err(error) => return Verdict::Fail(format!("property query failed: {error}")),
    };
    report.add_bytes("capacity", capacity);
    report.add_bytes("free", free);
    report.add("query_time_us", elapsed);
    if capacity > 0 && free <= capacity {
        Verdict::Pass
    } else {
        Verdict::Fail("implausible capacity or free space".to_string())
    }
}
