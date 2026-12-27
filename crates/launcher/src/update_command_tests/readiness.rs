use super::*;

#[test]
fn update_is_done_only_after_the_new_daemon_answers() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let asked = std::cell::Cell::new(false);

    let line = update_with_daemon(
        &data,
        &package_of(V2, b"daemon two"),
        |product, target, remaining| {
            assert_eq!(target, V2);
            assert_eq!(product.current_version().unwrap().as_deref(), Some(V2));
            let timeout = ReadinessSettings::defaults().timeout_ms;
            assert_eq!(remaining, std::time::Duration::from_millis(timeout));
            asked.set(true);
            Observation::Intact
        },
    )
    .unwrap();

    assert!(asked.get());
    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
}

/// A clock the observation itself can move forward.
impl Clock for std::rc::Rc<std::cell::Cell<std::time::Duration>> {
    fn elapsed(&self) -> std::time::Duration {
        self.get()
    }
    fn sleep(&mut self, duration: std::time::Duration) {
        self.set(self.get() + duration);
    }
}

#[test]
fn update_keeps_a_daemon_that_answered_in_time_when_cleanup_passes_the_deadline() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let clock = std::rc::Rc::new(std::cell::Cell::new(std::time::Duration::ZERO));

    let line = run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(&data),
        request_for(&package_of(V2, b"daemon two")),
        &[],
        Checks {
            files: |_: &ProductRoot, _: &str, _| Observation::Intact,
            // Answered during the last wait; ending the processes took one more second.
            daemon: |_: &ProductRoot, _: &str, remaining| {
                clock.set(clock.get() + remaining + std::time::Duration::from_secs(1));
                Observation::IntactInTime
            },
        },
        &mut clock.clone(),
    )
    .unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V2)
    );
}

#[test]
fn update_rolls_back_when_the_new_daemon_is_not_ready() {
    for (answer, reason) in [
        (Observation::Pending, "check_timeout"),
        (Observation::Rejected, "check_rejected"),
    ] {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");

        let error = update_with_daemon(&data, &package_of(V2, b"daemon two"), |_, _, _| answer)
            .unwrap_err();

        assert_eq!(
            error,
            format!(
                "update failed: the new version failed the daemon readiness check ({reason}); \
                 rolled back to {V1}"
            )
        );
        assert_eq!(
            product(&data).current_version().unwrap().as_deref(),
            Some(V1)
        );
        assert_eq!(activation_history(&data).last().unwrap(), V1);
    }
}

#[test]
fn an_elevated_session_is_refused_before_the_version_changes() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = journal_entries(&data).len();

    let error = as_administrator(|| {
        update_with_daemon(&data, &package_of(V2, b"daemon two"), |_, _, _| {
            Observation::Intact
        })
    })
    .unwrap_err();

    assert!(
        error.contains(ads_private_dir::ELEVATED_SESSION) && error.contains("nothing was changed"),
        "{error}"
    );
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
    assert!(!product(&data).version_dir(V2).exists());
    assert_eq!(journal_entries(&data).len(), before);
}

#[test]
fn the_daemon_of_a_version_with_altered_files_is_never_started() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let error = run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(&data),
        request_for(&package_of(V2, b"daemon two")),
        &[],
        Checks {
            files: |_: &ProductRoot, _: &str, _| Observation::Rejected,
            daemon: |_: &ProductRoot, _: &str, _| panic!("started an altered version"),
        },
        &mut JumpClock(std::time::Duration::ZERO),
    )
    .unwrap_err();

    assert!(error.contains("installed files check"), "{error}");
}

#[test]
fn update_rolls_back_when_the_new_version_is_never_confirmed() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let before = journal_entries(&data).len();

    let error = update_with(&data, &package_of(V2, b"daemon two"), |_, _, _| {
        Observation::Pending
    })
    .unwrap_err();

    assert_eq!(
        error,
        format!(
            "update failed: the new version failed the installed files check (check_timeout); \
             rolled back to {V1}"
        )
    );
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
    // The cancelled activation leaves the previous version as the latest one.
    let cfg = config();
    let dir = journal::open(&data_of(&data).join(&cfg.install_dir_relative)).unwrap();
    let history = journal::completion_details(&dir, &cfg.apply_journal_file, PACKAGE_STEP).unwrap();
    assert_eq!(history.last().map(String::as_str), Some(V1));
    assert!(journal_entries(&data).len() <= before + 3);
}

#[test]
fn update_cancels_the_journaled_activation_when_current_returns_to_previous() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let error = update_with(&data, &package_of(V2, b"daemon two"), |product, _, _| {
        product.switch_current(V1).unwrap();
        Observation::Rejected
    })
    .unwrap_err();

    assert!(error.contains("current version kept at"), "{error}");
    let cfg = config();
    let dir = journal::open(&data_of(&data).join(&cfg.install_dir_relative)).unwrap();
    let history = journal::completion_details(&dir, &cfg.apply_journal_file, PACKAGE_STEP).unwrap();
    assert_eq!(history.last().map(String::as_str), Some(V1));
}

#[test]
fn update_rolls_back_on_a_rejected_observation() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let error = update_with(&data, &package_of(V2, b"daemon two"), |_, _, _| {
        Observation::Rejected
    })
    .unwrap_err();

    assert!(error.contains("(check_rejected)"), "{error}");
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
}

#[test]
fn update_accepts_intact_files() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let line = update_with(&data, &package_of(V2, b"daemon two"), observe_activation).unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
}

#[test]
fn install_time_before_activation_does_not_use_up_the_check_deadline() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let line = update_at(
        &data,
        &package_of(V2, b"daemon two"),
        |_, _, _| Observation::Intact,
        std::time::Duration::from_secs(16),
    )
    .unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
}

#[test]
fn a_rejected_activation_is_reported_as_a_file_check_not_as_daemon_health() {
    for answer in [Observation::Pending, Observation::Rejected] {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");

        let error =
            update_with(&data, &package_of(V2, b"daemon two"), |_, _, _| answer).unwrap_err();

        assert!(error.contains("installed files check"), "{error}");
        assert!(!error.contains("health"), "{error}");
    }
}
