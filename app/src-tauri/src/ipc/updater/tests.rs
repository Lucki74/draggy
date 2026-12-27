use super::*;

#[test]
fn a_check_on_request_leaves_downloads_and_dev_builds_alone() {
    for status in ["idle", "current", "available", "error"] {
        assert!(checkable(status), "{status}");
    }
    for status in ["disabled", "checking", "downloading", "installing"] {
        assert!(!checkable(status), "{status}");
    }
}

#[test]
fn a_check_answering_during_a_download_leaves_it_alone() {
    let mut state = offered();
    state.begin_check(false);
    state.status = "downloading";
    assert!(!answer_lands(state.status));
    state.status = "installing";
    assert!(!answer_lands(state.status));
    for status in ["checking", "available"] {
        assert!(answer_lands(status), "{status}");
    }
}

#[test]
fn newer_compares_numbers_not_text() {
    assert!(is_newer("3.0.6", "3.0.5"));
    assert!(is_newer("3.10.0", "3.9.9"));
    assert!(is_newer("v4.0.0", "3.99.99"));
    assert!(!is_newer("3.0.5", "3.0.5"));
    assert!(!is_newer("3.0.4", "3.0.5"));
}

#[test]
fn dev_builds_compare_by_pre_release() {
    assert!(is_newer("3.0.20-dev.53", "3.0.20-dev.46"));
    assert!(is_newer("3.0.20-dev.100", "3.0.20-dev.99"));
    assert!(!is_newer("3.0.20-dev.46", "3.0.20-dev.46"));
    assert!(!is_newer("3.0.20-dev.46", "3.0.20-dev.53"));
    assert!(is_newer("3.0.20", "3.0.20-dev.53"));
    assert!(!is_newer("3.0.20-dev.53", "3.0.20"));
    assert!(is_newer("3.0.21-dev.1", "3.0.20"));
    assert!(!is_newer("3.0.19", "3.0.20-dev.46"));
}

#[test]
fn unparseable_versions_are_never_newer() {
    assert!(!is_newer("3.0", "3.0.5"));
    assert!(!is_newer("", "3.0.5"));
    assert!(!is_newer("3.0.6", "x.y.z"));
}

#[test]
fn notes_are_trimmed_and_blank_is_none() {
    assert_eq!(
        notes_text(Some("  Fixed things \n")),
        Some("Fixed things".to_owned())
    );
    assert_eq!(notes_text(Some("   ")), None);
    assert_eq!(notes_text(None), None);
}

#[test]
fn percent_rounds_and_caps() {
    assert_eq!(percent_of(0, Some(200)), 0);
    assert_eq!(percent_of(1, Some(3)), 33);
    assert_eq!(percent_of(2, Some(3)), 67);
    assert_eq!(percent_of(300, Some(200)), 100);
    assert_eq!(percent_of(50, None), 0);
}

#[test]
fn install_runs_only_for_a_found_newer_update() {
    assert!(may_install("available", Some("3.0.6"), "3.0.5"));
    assert!(!may_install("available", Some("3.0.5"), "3.0.5"));
    assert!(!may_install("idle", Some("3.0.6"), "3.0.5"));
    assert!(!may_install("downloading", Some("3.0.6"), "3.0.5"));
    assert!(!may_install("available", None, "3.0.5"));
}

#[test]
fn the_size_comes_from_the_feed_entry_the_update_downloads() {
    let feed = json!({ "platforms": {
        "linux-x86_64": { "url": "https://x/a.AppImage", "size": 190_000_000 },
        "linux-x86_64-deb": { "url": "https://x/a.deb", "size": 90_000_000 },
        "windows-x86_64": { "url": "https://x/a.exe" }
    }});
    assert_eq!(feed_size(&feed, "https://x/a.AppImage"), Some(190_000_000));
    assert_eq!(feed_size(&feed, "https://x/a.deb"), Some(90_000_000));
    assert_eq!(feed_size(&feed, "https://x/a.exe"), None);
    assert_eq!(feed_size(&feed, "https://x/other"), None);
}

#[test]
fn the_last_check_time_survives_a_restart() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join(CHECKED_FILE);
    assert_eq!(read_checked(&file), None);
    write_checked(&file, 1_764_678_720_000).expect("write");
    assert_eq!(read_checked(&file), Some(1_764_678_720_000));
    std::fs::write(&file, "garbage").expect("write");
    assert_eq!(read_checked(&file), None);
}

#[test]
fn failures_become_reasons_without_their_text() {
    assert_eq!(reason_of(&Error::ReleaseNotFound), "server");
    assert_eq!(reason_of(&Error::Network("403 Forbidden".into())), "server");
    assert_eq!(
        reason_of(&Error::TargetNotFound("linux-x86_64".into())),
        "feed"
    );
    assert_eq!(reason_of(&Error::EmptyEndpoints), "other");
}

#[test]
fn main_updates_are_off_unless_turned_on() {
    assert!(!main_updates_in(None));
    assert!(!main_updates_in(Some("not json")));
    assert!(!main_updates_in(Some(r#"{"mainUpdates":false}"#)));
    assert!(main_updates_in(Some(r#"{"mainUpdates":true}"#)));
    assert!(
        main_feed().ends_with(".json")
            && main_feed().contains("/download/build-latest-dev/latest-")
    );
}

#[test]
fn auto_update_is_on_unless_turned_off() {
    assert!(auto_update_in(None));
    assert!(auto_update_in(Some("not json")));
    assert!(auto_update_in(Some(r#"{"theme":"dark"}"#)));
    assert!(auto_update_in(Some(r#"{"autoUpdate":true}"#)));
    assert!(!auto_update_in(Some(r#"{"autoUpdate":false}"#)));
}

#[test]
fn the_setting_is_read_from_the_database_the_window_saves_to() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = crate::storage::Db::open(dir.path(), &crate::storage::test_diag(dir.path()));
    assert!(auto_update(&db));
    db.handle()
        .expect("open")
        .set_value(crate::theme::SETTINGS_KEY, r#"{"autoUpdate":false}"#)
        .expect("save");
    assert!(!auto_update(&db));
}

fn offered() -> State {
    let mut state = State::idle();
    state.settle(
        true,
        Answer::Offer {
            version: "3.0.19".into(),
            notes: Some("Build 19".into()),
            released_at: Some(1),
            size: Some(2),
        },
    );
    state
}

#[test]
fn a_failed_background_check_keeps_a_standing_offer_on_screen() {
    let mut state = offered();
    state.begin_check(false);
    assert_eq!(state.status, "available");
    state.settle(false, Answer::Failed("unreachable"));
    assert_eq!(state.status, "available");
    assert_eq!(state.version.as_deref(), Some("3.0.19"));
    assert_eq!(state.failed, None);
}

#[test]
fn a_failed_check_the_user_asked_for_says_so() {
    let mut state = offered();
    state.begin_check(true);
    assert_eq!(state.status, "checking");
    state.settle(true, Answer::Failed("timeout"));
    assert_eq!(
        (state.status, state.failed, state.reason),
        ("error", Some("check"), Some("timeout"))
    );

    let mut state = State::idle();
    state.begin_check(false);
    state.settle(false, Answer::Failed("server"));
    assert_eq!(state.status, "error");
}

#[test]
fn up_to_date_after_an_offer_drops_the_offered_version_and_notes() {
    let mut state = offered();
    state.settle(false, Answer::Current);
    let value = json!(state);
    assert_eq!(value["status"], "current");
    for key in ["version", "notes", "releasedAt", "size"] {
        assert!(value[key].is_null(), "{key}");
    }
}

#[test]
fn the_first_check_after_the_splash_runs_at_once_unless_the_splash_got_an_answer() {
    // The splash timed out, was skipped, showed the "updated" notice or did not check.
    assert_eq!(first_check_after_splash(&State::idle()), Duration::ZERO);
    assert_eq!(first_check_after_splash(&offered()), CHECK_INTERVAL);
    let mut current = State::idle();
    current.settle(true, Answer::Current);
    assert_eq!(first_check_after_splash(&current), CHECK_INTERVAL);
}

#[test]
fn idle_state_has_the_windows_shape() {
    let value = json!(State::idle());
    assert_eq!(value["status"], "idle");
    assert_eq!(value["percent"], 0);
    for key in [
        "version",
        "notes",
        "releasedAt",
        "size",
        "failed",
        "reason",
        "engine",
        "checkedAt",
    ] {
        assert!(value[key].is_null(), "{key}");
    }
}

#[test]
fn a_failed_engine_install_stays_named_on_the_tab() {
    let idle = json!(State::idle());
    assert_eq!(idle["engineFailed"], false);
    assert_eq!(idle["engineInstalling"], false);
    assert_eq!(idle["engineBusy"], false);

    let mut state = State::idle();
    state.apply_engine_status(
        UpdateStatus::Failed {
            tag: "b12870".to_owned(),
            error: "swap refused".to_owned(),
        },
        false,
    );
    assert_eq!(state.engine.as_deref(), Some("b12870"));
    assert!(state.engine_failed);
    assert!(!state.engine_busy);

    // A background check inside the three-day window leaves the standing failure on the tab.
    state.apply_engine_status(UpdateStatus::Recent, false);
    assert_eq!(state.engine.as_deref(), Some("b12870"));
    assert!(state.engine_failed);

    // User clicking Install while a model starts mid-download marks the engine busy.
    state.apply_engine_status(
        UpdateStatus::Available {
            tag: "b12870".to_owned(),
        },
        true,
    );
    assert_eq!(state.engine.as_deref(), Some("b12870"));
    assert!(!state.engine_failed);
    assert!(state.engine_busy);

    // App update settle keeps the busy engine state intact.
    state.settle(false, Answer::Current);
    assert_eq!(state.engine.as_deref(), Some("b12870"));
    assert!(state.engine_busy);

    // Installing clears the notice and busy flag.
    state.apply_engine_status(
        UpdateStatus::Installed {
            tag: "b12870".to_owned(),
            variant: "vulkan".to_owned(),
        },
        true,
    );
    assert_eq!(state.engine, None);
    assert!(!state.engine_failed);
    assert!(!state.engine_busy);
    assert_eq!(state.engine_installed.as_deref(), Some("b12870"));
}

#[tokio::test]
async fn install_pressed_during_a_background_engine_check_runs_after_it() {
    let check = engine_turn(false).expect("no check runs yet").await;
    assert!(
        engine_turn(false).is_none(),
        "a second background check is skipped"
    );
    let pressed = engine_turn(true).expect("Install waits for the running check");
    let install = tokio::spawn(async move { drop(pressed.await) });
    tokio::task::yield_now().await;
    assert!(!install.is_finished());
    drop(check);
    install.await.expect("Install runs after the check");
}
