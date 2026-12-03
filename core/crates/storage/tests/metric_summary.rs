//! The statistics page's summary: turns summed per model and local time bucket in the store, not in the window.

use std::time::Instant;

use draggy_storage::{MetricInput, MetricUnit, Storage};

const HOUR: f64 = 60.0 * 60.0 * 1000.0;
const DAY: f64 = 24.0 * HOUR;
/// 2026-07-15 12:00 UTC: far from midnight in every time zone the test might run in.
const NOON: f64 = 1_784_116_800_000.0;

fn turn(at: f64, model: &str, chat: &str) -> MetricInput {
    MetricInput {
        recorded_at: at,
        chat_id: Some(chat.to_owned()),
        model: model.to_owned(),
        prompt_tokens: 1000.0,
        response_tokens: 100.0,
        response_ms: 2000.0,
        loops: 1.0,
        ..MetricInput::default()
    }
}

fn billed(mut row: MetricInput, micros: Option<i64>, source: &str) -> MetricInput {
    row.provider_id = Some("anthropic".to_owned());
    row.kind = Some("billed".to_owned());
    row.input_tokens = Some(800);
    row.cache_read_tokens = Some(200);
    row.output_tokens = Some(100);
    row.cost_micros = micros;
    row.cost_source = Some(source.to_owned());
    row
}

fn store() -> (tempfile::TempDir, Storage) {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Storage::open(dir.path()).expect("the store opens");
    (dir, storage)
}

#[test]
fn hours_until_a_week_of_data_then_days_then_months_past_a_month() {
    assert_eq!(MetricUnit::for_span(0.0), MetricUnit::Hour);
    assert_eq!(MetricUnit::for_span(7.0 * DAY - 1.0), MetricUnit::Hour);
    assert_eq!(MetricUnit::for_span(7.0 * DAY), MetricUnit::Day);
    assert_eq!(MetricUnit::for_span(31.0 * DAY), MetricUnit::Day);
    assert_eq!(MetricUnit::for_span(31.0 * DAY + 1.0), MetricUnit::Month);
}

#[test]
fn a_range_with_four_days_of_data_is_summed_per_hour_and_model() {
    let (_dir, storage) = store();
    let rows = [
        billed(
            turn(NOON - 4.0 * DAY, "@a/sonnet", "c1"),
            Some(30_000),
            "reported",
        ),
        billed(
            turn(NOON + 60_000.0, "@a/sonnet", "c1"),
            Some(10_000),
            "table",
        ),
        billed(turn(NOON + 120_000.0, "@a/sonnet", "c2"), None, "unknown"),
        billed(
            turn(NOON + 180_000.0, "@a/sonnet", "c2"),
            Some(5_000),
            "estimated",
        ),
        turn(NOON + 240_000.0, "qwen3.6-27b", "c3"),
        turn(NOON + HOUR, "qwen3.6-27b", "c3"),
    ];
    for row in &rows {
        storage.record_metric(row).expect("recorded");
    }
    let mut late = turn(NOON + 300_000.0, "qwen3.6-27b", "c3");
    late.first_token_ms = Some(400.0);
    storage.record_metric(&late).expect("recorded");

    let summary = storage
        .summarize_metrics(NOON - 30.0 * DAY, NOON + 2.0 * HOUR)
        .expect("summary");
    assert_eq!(summary.unit, MetricUnit::Hour);
    assert_eq!(summary.first_at, Some(NOON - 4.0 * DAY));
    assert_eq!(summary.recorded_since, Some(NOON - 4.0 * DAY));
    assert_eq!(summary.chats, 3);
    assert!(
        summary
            .groups
            .iter()
            .all(|group| group.bucket.len() == "2026-07-15 12".len())
    );
    assert_eq!(summary.groups.len(), 4, "{:?}", summary.groups);

    let noon_sonnet = summary
        .groups
        .iter()
        .find(|group| group.model == "@a/sonnet" && group.replies == 3)
        .expect("the noon sonnet turns");
    assert_eq!(noon_sonnet.cost_micros, Some(15_000));
    assert_eq!(noon_sonnet.priced, 2);
    assert!(noon_sonnet.estimated);
    assert_eq!(noon_sonnet.input_tokens, 2400);
    assert_eq!(noon_sonnet.cache_read_tokens, 600);
    assert_eq!(noon_sonnet.prompt_tokens, 3000.0);
    assert_eq!(noon_sonnet.kind.as_deref(), Some("billed"));

    let noon_qwen = summary
        .groups
        .iter()
        .find(|group| group.model == "qwen3.6-27b" && group.replies == 2)
        .expect("the noon local turns");
    assert_eq!(noon_qwen.cost_micros, None);
    assert_eq!(noon_qwen.priced, 0);
    assert_eq!(
        noon_qwen.input_tokens, 2000,
        "falls back to the prompt count"
    );
    assert_eq!(noon_qwen.output_tokens, 200);
    assert_eq!(noon_qwen.response_ms, 4000.0);
    assert_eq!(
        (noon_qwen.first_token_ms, noon_qwen.first_token_count),
        (400.0, 1)
    );
}

#[test]
fn the_end_of_a_range_is_left_out_and_long_ranges_group_by_month() {
    let (_dir, storage) = store();
    for day in 0..60 {
        let at = NOON - f64::from(day) * DAY;
        storage
            .record_metric(&turn(at, "m", "c"))
            .expect("recorded");
    }
    let summary = storage.summarize_metrics(0.0, NOON).expect("summary");
    assert_eq!(summary.unit, MetricUnit::Month);
    assert_eq!(
        summary
            .groups
            .iter()
            .map(|group| group.replies)
            .sum::<i64>(),
        59
    );
    assert!(
        summary
            .groups
            .iter()
            .all(|group| group.bucket.len() == "2026-07".len())
    );

    let month = storage
        .summarize_metrics(NOON - 20.0 * DAY, NOON + 1.0)
        .expect("summary");
    assert_eq!(month.unit, MetricUnit::Day);
    assert_eq!(month.groups.len(), 21);
    assert_eq!(month.recorded_since, Some(NOON - 59.0 * DAY));

    let empty = storage
        .summarize_metrics(NOON + DAY, NOON + 2.0 * DAY)
        .expect("summary");
    assert_eq!(
        (empty.first_at, empty.chats, empty.groups.len()),
        (None, 0, 0)
    );
}

#[test]
fn the_last_seven_days_are_hourly_only_until_a_week_of_data_is_recorded() {
    let (_dir, storage) = store();
    for day in [3, 1] {
        let at = NOON - f64::from(day) * DAY;
        storage
            .record_metric(&turn(at, "m", "c"))
            .expect("recorded");
    }
    let week = |storage: &Storage| {
        storage
            .summarize_metrics(NOON - 7.0 * DAY, NOON)
            .expect("summary")
    };
    assert_eq!(week(&storage).unit, MetricUnit::Hour);

    storage
        .record_metric(&turn(NOON - 30.0 * DAY, "m", "c"))
        .expect("recorded");
    let summary = week(&storage);
    assert_eq!(summary.unit, MetricUnit::Day);
    assert!(
        summary
            .groups
            .iter()
            .all(|group| group.bucket.len() == "2026-07-15".len())
    );
}

/// The page's "All time" before and after: every row through `metrics:list`, or the summary. Run with --ignored.
#[test]
#[ignore]
fn measure_fifty_thousand_rows() {
    let (_dir, storage) = store();
    let models = [
        "@a/sonnet",
        "@b/gpt-5-mini",
        "@c/gemini-2.5-flash",
        "qwen3.6-27b",
        "gemma-4-e4b",
    ];
    for index in 0..50_000 {
        let at = NOON - f64::from(index) * (365.0 * DAY / 50_000.0);
        let row = billed(
            turn(at, models[index as usize % 5], &format!("c{}", index / 12)),
            Some(900),
            "table",
        );
        storage.record_metric(&row).expect("recorded");
    }
    let started = Instant::now();
    let rows = storage.list_metrics(0.0).expect("rows");
    let bytes = serde_json::to_vec(&rows).expect("json").len();
    println!(
        "list: {} rows, {} bytes of JSON, {:?}",
        rows.len(),
        bytes,
        started.elapsed()
    );
    let started = Instant::now();
    let summary = storage.summarize_metrics(0.0, NOON + 1.0).expect("summary");
    let bytes = serde_json::to_vec(&summary).expect("json").len();
    println!(
        "summary: {} groups, {} bytes of JSON, {:?}",
        summary.groups.len(),
        bytes,
        started.elapsed()
    );
}
