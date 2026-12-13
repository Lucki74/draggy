//! The system zone's offset, which the budget's local day and month are read from. The checks hold in any zone, so
//! they pass wherever the suite runs; `shared/fixtures/agentstate/budgetGuard.json` pins the rule around clock changes.

use draggy_storage::Storage;

const HOUR: f64 = 60.0 * 60.0 * 1000.0;
/// 2026-11-10 15:00 UTC.
const NOW: f64 = 1_794_322_800_000.0;

#[test]
fn the_offset_is_whole_minutes_within_a_day_of_utc() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Storage::open(dir.path()).expect("the store opens");
    for at in [NOW, NOW + 0.5, NOW - 183.0 * 24.0 * HOUR] {
        let offset = storage.local_offset(at).expect("offset");
        assert!(
            offset.abs() <= 14.0 * HOUR && offset % 60_000.0 == 0.0,
            "{offset}"
        );
    }
}
