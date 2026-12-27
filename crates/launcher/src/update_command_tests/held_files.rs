use std::{cell::RefCell, os::windows::fs::OpenOptionsExt, time::Duration};

use super::*;
use crate::supervisor::tests::hold_folder;

const SHARE_NONE: u32 = 0;
const SHARE_READ: u32 = 1;

/// Another process holding a file; `HolderClock` releases it after some launcher pauses.
struct Holder {
    file: RefCell<Option<fs::File>>,
}

impl Holder {
    fn new() -> Self {
        Self {
            file: RefCell::new(None),
        }
    }
    fn hold(&self, path: &Path, share: u32) {
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(share)
            .open(path)
            .unwrap();
        self.file.replace(Some(file));
    }
}

struct HolderClock<'a> {
    now: Duration,
    waits: u32,
    release_after: u32,
    holder: &'a Holder,
}

impl<'a> HolderClock<'a> {
    fn new(holder: &'a Holder, release_after: u32) -> Self {
        Self {
            now: Duration::ZERO,
            waits: 0,
            release_after,
            holder,
        }
    }
}

impl Clock for HolderClock<'_> {
    fn elapsed(&self) -> Duration {
        self.now
    }
    fn sleep(&mut self, duration: Duration) {
        self.now += duration;
        self.waits += 1;
        if self.waits == self.release_after {
            self.holder.file.take();
        }
    }
}

fn pointer_of(data: &TestDir) -> PathBuf {
    let cfg = config();
    data_of(data)
        .join(&cfg.product_dir_name)
        .join(&cfg.current_file_name)
}

#[test]
fn rollback_waits_for_a_briefly_held_file() {
    for (held, share) in [
        ("previous version", SHARE_NONE),
        ("pointer", SHARE_NONE),
        ("pointer", SHARE_READ),
    ] {
        let data = TestDir::new();
        seed_install(&data, V1, b"daemon one");
        let path = match held {
            "pointer" => pointer_of(&data),
            _ => versions_of(&data).join(V1).join("bin/daemon"),
        };
        let holder = Holder::new();
        let mut clock = HolderClock::new(&holder, 2);

        let error = update_on(
            &data,
            &package_of(V2, b"daemon two"),
            |_, _, _| {
                holder.hold(&path, share);
                Observation::Rejected
            },
            &mut clock,
        )
        .unwrap_err();

        assert!(
            error.ends_with(&format!("(check_rejected); rolled back to {V1}")),
            "{held} shared as {share}: {error}"
        );
        assert_eq!(clock.waits, 2);
        assert!(product(&data).is_installed_current(V1).unwrap());
        assert_eq!(activation_history(&data), [V1]);
    }
}

#[test]
fn a_briefly_held_versions_folder_does_not_roll_back_the_new_version() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let holder = Holder::new();
    let mut clock = HolderClock::new(&holder, 1);
    let checks = std::cell::Cell::new(0);

    let line = update_on(
        &data,
        &package_of(V2, b"daemon two"),
        |product, target, remaining| {
            if checks.replace(checks.get() + 1) == 0 {
                holder.file.replace(Some(hold_folder(&versions_of(&data))));
            }
            observe_activation(product, target, remaining)
        },
        &mut clock,
    )
    .unwrap();

    assert_eq!(line, format!("update: done ({V1} -> {V2})"));
    assert_eq!((checks.get(), clock.waits), (2, 1));
    assert!(product(&data).is_installed_current(V2).unwrap());
    assert_eq!(activation_history(&data), [V1, V2]);
}

#[test]
fn rollback_gives_up_at_the_deadline_when_the_file_stays_held() {
    let data = TestDir::new();
    seed_install(&data, V1, b"daemon one");
    let holder = Holder::new();
    let mut clock = HolderClock::new(&holder, u32::MAX);

    let error = update_on(
        &data,
        &package_of(V2, b"daemon two"),
        |_, _, _| {
            holder.hold(&versions_of(&data).join(V1).join("bin/daemon"), SHARE_NONE);
            Observation::Rejected
        },
        &mut clock,
    )
    .unwrap_err();

    assert!(
        error.contains(&format!("rollback to {V1} failed")),
        "{error}"
    );
    assert_eq!(
        clock.now,
        Duration::from_millis(config().activation_check_timeout_ms)
    );
    holder.file.take();
    assert!(product(&data).is_installed_current(V2).unwrap());
    let lines = rollback::run_command(true, false, data_local(&data), &[]).unwrap();
    assert_eq!(lines, [format!("rollback: done ({V2} -> {V1})")]);
}
