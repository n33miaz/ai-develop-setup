use super::*;

#[test]
fn expired_deadline_stops_the_installed_version_check() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let observation = observe_activation(&product(&data), V1, std::time::Duration::ZERO);

    assert_eq!(observation, Observation::Pending);
    let error = product(&data)
        .check_installed_until(V1, Some(std::time::Instant::now()))
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
}

#[test]
fn tampered_or_unreceipted_activation_is_rejected_at_once() {
    let long = std::time::Duration::from_secs(15);
    let tampered = TestDir::new();
    seed_install(&tampered, V1, b"daemon one");
    fs::write(versions_of(&tampered).join(V1).join("bin/daemon"), b"evil").unwrap();
    assert_eq!(
        observe_activation(&product(&tampered), V1, long),
        Observation::Rejected
    );

    let planted = TestDir::new();
    seed_install(&planted, V1, b"daemon one");
    fs::write(versions_of(&planted).join(V1).join("bin/extra"), b"x").unwrap();
    assert_eq!(
        observe_activation(&product(&planted), V1, long),
        Observation::Rejected
    );

    let unreceipted = TestDir::new();
    seed_install(&unreceipted, V1, b"daemon one");
    fs::remove_file(versions_of(&unreceipted).join(format!(".{V1}.receipt"))).unwrap();
    assert_eq!(
        observe_activation(&product(&unreceipted), V1, long),
        Observation::Rejected
    );
}

#[test]
fn update_rolls_back_a_tampered_activation() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");

    let error = update_with(
        &data,
        &package_of(V2, b"daemon two"),
        |product, target, remaining| {
            let daemon = versions_of(&data).join(target).join("bin/daemon");
            fs::write(daemon, b"tampered").unwrap();
            observe_activation(product, target, remaining)
        },
    )
    .unwrap_err();

    assert!(error.contains("(check_rejected)"), "{error}");
    assert_eq!(
        product(&data).current_version().unwrap().as_deref(),
        Some(V1)
    );
}

#[test]
fn expired_deadline_stops_the_check_of_a_version_without_files() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let versions = versions_of(&data);
    ads_private_dir::create_dir(
        &versions.join(V3),
        &ads_private_dir::Identity::current().unwrap(),
    )
    .unwrap();
    let receipt = serde_json::json!({ "version": V3, "files": {}, "directories": [] });
    fs::write(
        versions.join(format!(".{V3}.receipt")),
        serde_json::to_vec(&receipt).unwrap(),
    )
    .unwrap();
    product(&data).check_installed(V3).unwrap();

    let error = product(&data)
        .check_installed_until(V3, Some(std::time::Instant::now()))
        .unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
}

#[test]
fn only_transient_errors_keep_the_activation_pending() {
    use std::io::{Error, ErrorKind};

    assert!(is_transient(&Error::from(ErrorKind::TimedOut)));
    assert!(is_transient(&Error::from(ErrorKind::Interrupted)));
    assert!(!is_transient(&Error::other(
        "version differs from its install receipt"
    )));
    assert!(!is_transient(&Error::from(ErrorKind::PermissionDenied)));
    assert!(!is_transient(&Error::from(ErrorKind::NotFound)));
    assert_eq!(is_transient(&Error::from_raw_os_error(32)), cfg!(windows));
}

#[test]
fn only_transient_errors_are_retried_and_only_until_the_timeout() {
    use std::{
        io::{Error, ErrorKind},
        time::Duration,
    };

    let settings = CheckSettings {
        timeout_ms: 1200,
        poll_interval_ms: 500,
    };
    let run = |kind: ErrorKind, failures: u32| {
        // The time spent before the call does not count.
        let mut clock = JumpClock(Duration::from_secs(60));
        let mut attempts = 0;
        let result = retry_transient(&mut clock, settings, || {
            attempts += 1;
            if attempts > failures {
                Ok(())
            } else {
                Err(Error::from(kind))
            }
        });
        let waited = clock.0 - Duration::from_secs(60);
        (result.map_err(|error| error.kind()), attempts, waited)
    };

    assert_eq!(
        run(ErrorKind::Interrupted, 2),
        (Ok(()), 3, Duration::from_millis(1000))
    );
    assert_eq!(
        run(ErrorKind::Interrupted, u32::MAX),
        (Err(ErrorKind::Interrupted), 4, Duration::from_millis(1200))
    );
    assert_eq!(
        run(ErrorKind::PermissionDenied, 1),
        (Err(ErrorKind::PermissionDenied), 1, Duration::ZERO)
    );
}
