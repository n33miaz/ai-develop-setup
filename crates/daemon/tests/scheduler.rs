#[path = "common/temp.rs"]
mod temp;

use ads_core::drift::{BlockState, Config, Report, Sweep, Target};
use ads_daemon::scheduler::{Clock, DRIFT_REPORT_FILE, Periodic, drift_interval, run_drift_check};
use ads_private_dir::ControlDir;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Default)]
struct FakeClock(Rc<Cell<u64>>);

impl FakeClock {
    fn set(&self, secs: u64) {
        self.0.set(secs);
    }
}

impl Clock for FakeClock {
    fn now_secs(&self) -> u64 {
        self.0.get()
    }
}

const RENDERED: &str = "<!-- ads:begin instructions v1 -->\nrule one\n<!-- ads:end -->\n";

fn config() -> Config {
    Config::from_toml(ads_core::drift::DEFAULT_CONFIG).unwrap()
}

#[test]
fn default_interval_is_one_day() {
    assert_eq!(drift_interval(&config()), Duration::from_secs(86_400));
}

#[test]
fn runs_first_then_waits_for_the_interval() {
    let clock = FakeClock::default();
    clock.set(1_000);
    let mut periodic = Periodic::new(clock.clone(), Duration::from_secs(100));
    let mut runs = 0;
    assert!(periodic.run_if_due(|| runs += 1).is_some());
    assert!(periodic.run_if_due(|| runs += 1).is_none());
    clock.set(1_099);
    assert!(periodic.run_if_due(|| runs += 1).is_none());
    clock.set(1_100);
    assert!(periodic.run_if_due(|| runs += 1).is_some());
    assert_eq!(runs, 2);
}

#[test]
fn clock_going_back_counts_as_due_and_zero_interval_does_not_spin() {
    let clock = FakeClock::default();
    clock.set(5_000);
    let mut periodic = Periodic::new(clock.clone(), Duration::ZERO);
    assert!(periodic.run_if_due(|| ()).is_some());
    assert!(periodic.run_if_due(|| ()).is_none());
    clock.set(10);
    assert!(periodic.run_if_due(|| ()).is_some());
}

#[test]
fn failing_task_is_not_retried_before_the_interval() {
    let clock = FakeClock::default();
    let mut periodic = Periodic::new(clock.clone(), Duration::from_secs(60));
    assert!(periodic.run_if_due(|| Err::<(), _>("boom")).is_some());
    assert!(periodic.run_if_due(|| Err::<(), _>("boom")).is_none());
}

#[tokio::test(start_paused = true)]
async fn drive_runs_on_each_interval() {
    let clock = FakeClock::default();
    let mut periodic = Periodic::new(clock.clone(), Duration::from_secs(10));
    let runs = Cell::new(0u32);
    let ticker = clock.clone();
    let _ = tokio::time::timeout(Duration::from_secs(35), async {
        let advance = async {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                ticker.set(ticker.0.get() + 1);
            }
        };
        let drive = periodic.drive(Duration::from_secs(1), || runs.set(runs.get() + 1));
        tokio::join!(advance, drive)
    })
    .await;
    assert_eq!(runs.get(), 4);
}

#[test]
fn drift_report_is_written_to_the_private_folder_without_text() {
    let scratch = temp::Scratch::with_files(
        &format!("drift-{}", ads_daemon::events::new_id().unwrap()),
        &[],
    )
    .with_subdirs(&[("private", &[DRIFT_REPORT_FILE])]);
    let private = scratch.path().join("private");
    ads_private_dir::create_dir(&private, &ads_private_dir::Identity::current().unwrap()).unwrap();
    let dir = ControlDir::open_user_owned(&private, false).unwrap();
    let edited = "<!-- ads:begin instructions v1 -->\nedited\n<!-- ads:end -->\n";
    let targets = [
        Target {
            id: "current",
            content: Some(RENDERED),
        },
        Target {
            id: "edited",
            content: Some(edited),
        },
        Target {
            id: "missing",
            content: None,
        },
    ];
    let secret_line = "please use Co-authored-by trailers, sentinel-text";
    let sweeps = [Sweep {
        id: "handoff",
        content: secret_line,
    }];
    let report = run_drift_check(&dir, RENDERED, &targets, &sweeps, &config()).unwrap();

    let state = |id| report.targets.iter().find(|t| t.id == id).unwrap().state;
    assert_eq!(state("current"), BlockState::Current);
    assert_eq!(state("edited"), BlockState::Edited);
    assert_eq!(state("missing"), BlockState::Missing);
    assert_eq!(report.stale.len(), 1);

    let bytes = std::fs::read(private.join(DRIFT_REPORT_FILE)).unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(!text.contains("sentinel-text"));
    assert_eq!(serde_json::from_slice::<Report>(&bytes).unwrap(), report);

    let again = run_drift_check(&dir, RENDERED, &targets[..1], &[], &config()).unwrap();
    assert!(again.summary().is_clean());
    let replaced: Report =
        serde_json::from_slice(&std::fs::read(private.join(DRIFT_REPORT_FILE)).unwrap()).unwrap();
    assert_eq!(replaced, again);
}
