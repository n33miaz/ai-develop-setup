use crate::host_tuning::{DevDrive, HOST_TUNING_DEFAULTS, HostTuning, Priority};

fn defaults() -> toml::Table {
    toml::from_str(HOST_TUNING_DEFAULTS).unwrap()
}

#[test]
fn reads_the_shipped_defaults() {
    let config = HostTuning::parse(HOST_TUNING_DEFAULTS).unwrap();
    assert_eq!(config.executor_priority_work_hours, Priority::BelowNormal);
    assert_eq!(config.executor_priority_off_hours, Priority::Normal);
    assert_eq!(config.work_hours, "Mon-Fri 09:00-19:00");
    assert_eq!(config.scheduled_task_priority, 4);
    assert_eq!(config.mem_light_executor_gb, 0.5);
    assert_eq!(config.mem_heavy_executor_gb, 2.0);
    assert_eq!(config.mem_headroom_work_gb, 3.5);
    assert_eq!(config.mem_headroom_off_gb, 1.0);
    assert_eq!(config.max_heavy_work, 2);
    assert_eq!(config.max_heavy_off, 3);
    assert_eq!(config.cargo_build_jobs, 2);
    assert_eq!(config.rust_max_parallel_builds, 2);
    assert!(!config.sccache_enabled);
    assert_eq!(config.sccache_cache_gb, 10);
    assert!(config.record_quota_per_run);
    assert_eq!(config.free_class_time_limit_min, 30);
    assert_eq!(config.max_top_tier_runs_per_account, 1);
    assert_eq!(config.dev_drive, DevDrive::Off);
    assert_eq!(config.min_free_disk_gb, 20);
    assert!(config.long_paths_enabled);
}

#[test]
fn defaults_helper_matches_the_shipped_file() {
    assert!(HostTuning::defaults().is_ok());
}

#[test]
fn rejects_missing_or_mistyped_settings() {
    let defaults = defaults();
    assert_eq!(defaults.len(), 20);
    for key in defaults.keys() {
        let mut config = defaults.clone();
        config.remove(key);
        let error = HostTuning::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");

        config.insert(key.clone(), toml::Value::Array(vec![]));
        let error = HostTuning::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{error}");
    }
}

#[test]
fn rejects_unknown_settings() {
    let mut config = defaults();
    config.insert("surprise".into(), true.into());
    let error = HostTuning::parse(&config.to_string()).unwrap_err();
    assert!(error.to_string().contains("surprise"), "{error}");
}

#[test]
fn rejects_invalid_values() {
    let defaults = defaults();
    for (key, value) in [
        ("executor_priority_work_hours", toml::Value::from("High")),
        ("executor_priority_off_hours", "".into()),
        ("dev_drive", "maybe".into()),
        ("work_hours", "".into()),
        ("work_hours", "Mon-Fri".into()),
        ("work_hours", "Fri-Mon 09:00-19:00".into()),
        ("work_hours", "Mon-Fri 19:00-09:00".into()),
        ("work_hours", "Mon-Fri 9:00-19:00".into()),
        ("work_hours", "Mon-Fri 09:00-24:00".into()),
        ("work_hours", "Mon-Fri 09:00-19:60".into()),
        ("work_hours", "Xyz 09:00-19:00".into()),
        ("scheduled_task_priority", 11.into()),
        ("scheduled_task_priority", (-1).into()),
        ("mem_light_executor_gb", 0.0.into()),
        ("mem_headroom_off_gb", (-1.0).into()),
        ("mem_headroom_work_gb", f64::NAN.into()),
        ("mem_light_executor_gb", 3.0.into()),
        ("max_heavy_work", 0.into()),
        ("max_heavy_off", (-1).into()),
        ("cargo_build_jobs", 0.into()),
        ("rust_max_parallel_builds", 0.into()),
        ("free_class_time_limit_min", 0.into()),
        ("max_top_tier_runs_per_account", 0.into()),
    ] {
        let mut config = defaults.clone();
        config.insert(key.into(), value);
        let error = HostTuning::parse(&config.to_string()).unwrap_err();
        assert!(error.to_string().contains(key), "{key}: {error}");
    }
}

#[test]
fn accepts_other_valid_values() {
    let mut config = defaults();
    config.insert("work_hours".into(), "Sat 08:30-12:00".into());
    config.insert("dev_drive".into(), "auto".into());
    config.insert("executor_priority_work_hours".into(), "Idle".into());
    let config = HostTuning::parse(&config.to_string()).unwrap();
    assert_eq!(config.dev_drive, DevDrive::Auto);
    assert_eq!(config.executor_priority_work_hours, Priority::Idle);
}
