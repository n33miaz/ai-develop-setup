use super::*;

#[test]
fn increases_retry_delay_caps_it_and_stops_after_exits() {
    let config = config();
    let mut process = Process::new(fixture(None), true);
    for (index, delay) in [20, 40, 40].into_iter().enumerate() {
        assert!(process.tick(&config).unwrap());
        let child = process.child.as_mut().unwrap();
        child.wait().unwrap();
        assert!(process.tick(&config).unwrap());
        let (at, wait) = process.retry.unwrap();
        assert_eq!(wait, Duration::from_millis(delay));
        // Move the retry clock directly so assertions never depend on machine load.
        process.retry = Some((at + wait, wait));
        assert!(!process.tick(&config).unwrap());
        process.retry = Some((at, Duration::ZERO));
        assert_eq!(process.state.restarts, index as u64);
    }
    assert!(process.state.gave_up);
    assert_eq!(process.state.last_exit.as_ref().unwrap().code, Some(0));
    assert!(!process.tick(&config).unwrap());
    process.restart().unwrap();
    assert!(process.tick(&config).unwrap());
    process.stop().unwrap();
    assert!(process.failures.is_empty());
}

#[test]
fn counts_slow_failures_until_the_window_expires() {
    let config = config();
    let start = Instant::now();
    let mut process = Process::new(fixture(None), true);
    for seconds in [0, 31, 62] {
        process.schedule_retry(&config, start + Duration::from_secs(seconds));
    }
    assert!(process.state.gave_up);
    process.restart().unwrap();
    process.schedule_retry(&config, start);
    process.schedule_retry(
        &config,
        start + Duration::from_millis(config.crash_window_ms),
    );
    assert_eq!(process.state.failures_in_window, 1);
    assert!(!process.state.gave_up);
    assert_eq!(process.retry.unwrap().1, Duration::from_millis(20));
}

#[test]
fn records_spawn_error_and_honors_retry_limit() {
    let mut config = config();
    config.crash_window_limit = 1;
    let dir = TestDir::new();
    let mut process = Process::new(Command::new(dir.0.join("missing")), true);
    assert!(process.tick(&config).unwrap());
    assert!(process.state.last_error.is_some());
    assert!(process.state.pid.is_none());
    assert!(process.state.gave_up);
    assert!(!process.tick(&config).unwrap());
}
