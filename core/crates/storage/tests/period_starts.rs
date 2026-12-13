//! Where the budget's local day and month begin, as the system's zone reads them. The checks hold in any zone, so
//! they pass wherever the suite runs.

use draggy_storage::Storage;

const HOUR: f64 = 60.0 * 60.0 * 1000.0;
/// 2026-11-10 15:00 UTC, the 10th in every zone, and a month after most DST changes.
const NOW: f64 = 1_794_322_800_000.0;

#[test]
fn the_day_and_month_begin_at_the_boundary_before_now() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Storage::open(dir.path()).expect("the store opens");
    let (day, month) = storage.local_period_starts(NOW).expect("starts");
    assert!(day <= NOW && NOW - day < 25.0 * HOUR, "day {day}");
    assert!(
        month < day && day - month < 32.0 * 25.0 * HOUR,
        "month {month}"
    );

    // Each start is its own period's start, and a millisecond before it is the period before.
    let (day_of_day, month_of_month) = (
        storage.local_period_starts(day).expect("day").0,
        storage.local_period_starts(month).expect("month").1,
    );
    assert_eq!((day_of_day, month_of_month), (day, month));
    let (before_day, _) = storage.local_period_starts(day - 1.0).expect("before day");
    let (_, before_month) = storage
        .local_period_starts(month - 1.0)
        .expect("before month");
    assert!(before_day < day && before_month < month);
}
