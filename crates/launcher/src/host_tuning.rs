//! Host tuning parameters read from `defaults/host-tuning.toml`.

use serde::Deserialize;

pub(crate) const HOST_TUNING_DEFAULTS: &str = include_str!("../../../defaults/host-tuning.toml");

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub(crate) enum Priority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DevDrive {
    Off,
    Auto,
    On,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
pub(crate) struct HostTuning {
    pub(crate) executor_priority_work_hours: Priority,
    pub(crate) executor_priority_off_hours: Priority,
    pub(crate) work_hours: String,
    pub(crate) scheduled_task_priority: u8,
    pub(crate) mem_light_executor_gb: f64,
    pub(crate) mem_heavy_executor_gb: f64,
    pub(crate) mem_headroom_work_gb: f64,
    pub(crate) mem_headroom_off_gb: f64,
    pub(crate) max_heavy_work: u32,
    pub(crate) max_heavy_off: u32,
    pub(crate) cargo_build_jobs: u32,
    pub(crate) rust_max_parallel_builds: u32,
    pub(crate) sccache_enabled: bool,
    pub(crate) sccache_cache_gb: u32,
    pub(crate) record_quota_per_run: bool,
    pub(crate) free_class_time_limit_min: u32,
    pub(crate) max_top_tier_runs_per_account: u32,
    pub(crate) dev_drive: DevDrive,
    pub(crate) min_free_disk_gb: u32,
    pub(crate) long_paths_enabled: bool,
}

fn minutes(text: &str) -> Option<u32> {
    let (hours, mins) = text.split_once(':')?;
    let plain = |part: &str| part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit());
    if !plain(hours) || !plain(mins) {
        return None;
    }
    let (hours, mins) = (hours.parse::<u32>().ok()?, mins.parse::<u32>().ok()?);
    (hours < 24 && mins < 60).then_some(hours * 60 + mins)
}

fn valid_work_hours(text: &str) -> bool {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let Some((days, range)) = text.split_once(' ') else {
        return false;
    };
    let day = |name: &str| DAYS.iter().position(|d| *d == name);
    let days_ok = match days.split_once('-') {
        Some((from, to)) => matches!((day(from), day(to)), (Some(a), Some(b)) if a <= b),
        None => day(days).is_some(),
    };
    let hours_ok = match range.split_once('-') {
        Some((from, to)) => matches!((minutes(from), minutes(to)), (Some(a), Some(b)) if a < b),
        None => false,
    };
    days_ok && hours_ok
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

impl HostTuning {
    pub(crate) fn parse(input: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let config: Self = toml::from_str(input)?;
        if !valid_work_hours(&config.work_hours) {
            return Err("work_hours must look like \"Mon-Fri 09:00-19:00\"".into());
        }
        if config.scheduled_task_priority > 10 {
            return Err("scheduled_task_priority must be between 0 and 10".into());
        }
        let memory = [
            ("mem_light_executor_gb", config.mem_light_executor_gb),
            ("mem_heavy_executor_gb", config.mem_heavy_executor_gb),
            ("mem_headroom_work_gb", config.mem_headroom_work_gb),
            ("mem_headroom_off_gb", config.mem_headroom_off_gb),
        ];
        if let Some((name, _)) = memory.into_iter().find(|(_, value)| !positive(*value)) {
            return Err(format!("{name} must be a positive number").into());
        }
        if config.mem_light_executor_gb > config.mem_heavy_executor_gb {
            return Err("mem_light_executor_gb must not exceed mem_heavy_executor_gb".into());
        }
        let counts = [
            ("max_heavy_work", config.max_heavy_work),
            ("max_heavy_off", config.max_heavy_off),
            ("cargo_build_jobs", config.cargo_build_jobs),
            ("rust_max_parallel_builds", config.rust_max_parallel_builds),
            (
                "free_class_time_limit_min",
                config.free_class_time_limit_min,
            ),
            (
                "max_top_tier_runs_per_account",
                config.max_top_tier_runs_per_account,
            ),
        ];
        if let Some((name, _)) = counts.into_iter().find(|(_, value)| *value == 0) {
            return Err(format!("{name} must be at least 1").into());
        }
        Ok(config)
    }

    #[allow(dead_code)]
    pub(crate) fn defaults() -> Result<Self, Box<dyn std::error::Error>> {
        Self::parse(HOST_TUNING_DEFAULTS)
    }
}
