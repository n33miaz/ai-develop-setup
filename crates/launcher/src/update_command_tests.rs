use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

use super::*;
use crate::{
    install,
    plan::UserEnv,
    rollback,
    supervisor::tests::{TestDir, as_administrator},
    verify::PackageLimits,
};

#[path = "update_command_tests/apply.rs"]
mod apply;
#[path = "update_command_tests/file_checks.rs"]
mod file_checks;
#[cfg(windows)]
#[path = "update_command_tests/held_files.rs"]
mod held_files;
#[path = "update_command_tests/readiness.rs"]
mod readiness;
#[path = "update_command_tests/recovery.rs"]
mod recovery;
#[path = "update_command_tests/refusals.rs"]
mod refusals;

const V1: &str = "dev-20300102-0123456";
const V2: &str = "dev-20300103-0123457";
const V3: &str = "dev-20300104-0123458";
const LIMITS: PackageLimits = PackageLimits {
    max_file_bytes: 1024,
    max_total_bytes: 4096,
};

fn config() -> InstallerConfig {
    InstallerConfig::defaults().unwrap()
}

/// Normalized path of `data`, free of `.` and `..` components as required by `Layout::root_in`.
fn data_of(data: &TestDir) -> PathBuf {
    let mut out = PathBuf::new();
    for part in data.0.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn data_local(data: &TestDir) -> Option<OsString> {
    Some(data_of(data).into_os_string())
}

fn data_env(data: &TestDir) -> UserEnv {
    UserEnv {
        local_app_data: data_local(data),
        ..Default::default()
    }
}

/// A signed package folder `pkg` of `build` holding `bin/daemon`.
fn package_of(build: &str, content: &[u8]) -> TestDir {
    let dir = TestDir::new();
    fs::create_dir_all(dir.0.join("pkg/bin")).unwrap();
    fs::write(dir.0.join("pkg/bin/daemon"), content).unwrap();
    let manifest = crate::verify::tests::manifest_for(build, &[("bin/daemon", content)]);
    let manifest_path = dir.0.join("pkg.update.json");
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    crate::verify::tests::sign(&manifest_path);
    dir
}

fn request_for(package: &TestDir) -> PackageRequest {
    PackageRequest {
        root: package.0.join("pkg"),
        manifest: None,
        limits: LIMITS,
        trust: crate::verify::tests::test_trust(&package.0),
    }
}

fn seed_install(data: &TestDir, build: &str, content: &[u8]) {
    let package = package_of(build, content);
    installer_apply::run_install(
        true,
        false,
        data_env(data),
        Some(request_for(&package)),
        &[],
    )
    .unwrap();
}

/// `--update` without `--allow-downgrade`, the default.
fn run_command(
    consent: bool,
    dry_run: bool,
    local_app_data: Option<OsString>,
    request: PackageRequest,
    protected: &[PathBuf],
) -> Result<String, String> {
    let mode = Mode {
        consent,
        dry_run,
        allow_downgrade: false,
    };
    super::run_command(mode, local_app_data, request, protected)
}

fn update_allowing_downgrade(
    data: &TestDir,
    package: &TestDir,
    dry_run: bool,
) -> Result<String, String> {
    let mode = Mode {
        consent: !dry_run,
        dry_run,
        allow_downgrade: true,
    };
    run_with_check(
        mode,
        data_local(data),
        request_for(package),
        &[],
        Checks {
            files: observe_activation,
            daemon: |_: &ProductRoot, _: &str, _| Observation::Intact,
        },
        &mut SystemClock::start(),
    )
}

fn update(data: &TestDir, package: &TestDir) -> Result<String, String> {
    update_on(data, package, observe_activation, &mut SystemClock::start())
}

fn product(data: &TestDir) -> ProductRoot {
    let cfg = config();
    install::Layout::from_settings(
        &cfg.product_dir_name,
        &cfg.versions_dir_name,
        &cfg.current_file_name,
        cfg.uninstall_max_depth,
    )
    .and_then(|layout| layout.root_in(&data_of(data), &[]))
    .unwrap()
}

fn installed_file(data: &TestDir, version: &str) -> Vec<u8> {
    let cfg = config();
    fs::read(
        data_of(data)
            .join(&cfg.product_dir_name)
            .join(&cfg.versions_dir_name)
            .join(version)
            .join("bin/daemon"),
    )
    .unwrap()
}

/// Every path under `root` with its file bytes (`None` for directories).
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    if !root.exists() {
        return out;
    }
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path.clone());
                out.insert(path, None);
            } else {
                out.insert(path.clone(), Some(fs::read(&path).unwrap()));
            }
        }
    }
    out
}

fn journal_entries(data: &TestDir) -> Vec<serde_json::Value> {
    let cfg = config();
    let path = data_of(data)
        .join(&cfg.install_dir_relative)
        .join(&cfg.apply_journal_file);
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

struct JumpClock(std::time::Duration);

impl Clock for JumpClock {
    fn elapsed(&self) -> std::time::Duration {
        self.0
    }
    fn sleep(&mut self, duration: std::time::Duration) {
        self.0 += duration;
    }
}

fn update_with(
    data: &TestDir,
    package: &TestDir,
    observe: impl Fn(&ProductRoot, &str, std::time::Duration) -> Observation,
) -> Result<String, String> {
    update_at(data, package, observe, std::time::Duration::ZERO)
}

fn update_at(
    data: &TestDir,
    package: &TestDir,
    observe: impl Fn(&ProductRoot, &str, std::time::Duration) -> Observation,
    start: std::time::Duration,
) -> Result<String, String> {
    update_on(data, package, observe, &mut JumpClock(start))
}

fn update_on(
    data: &TestDir,
    package: &TestDir,
    observe: impl Fn(&ProductRoot, &str, std::time::Duration) -> Observation,
    clock: &mut impl Clock,
) -> Result<String, String> {
    run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(data),
        request_for(package),
        &[],
        Checks {
            files: observe,
            daemon: |_: &ProductRoot, _: &str, _| Observation::Intact,
        },
        clock,
    )
}

/// An update whose files are intact and whose daemon gives `answer`.
fn update_with_daemon(
    data: &TestDir,
    package: &TestDir,
    answer: impl Fn(&ProductRoot, &str, std::time::Duration) -> Observation,
) -> Result<String, String> {
    run_with_check(
        Mode {
            consent: true,
            ..Mode::default()
        },
        data_local(data),
        request_for(package),
        &[],
        Checks {
            files: |_: &ProductRoot, _: &str, _| Observation::Intact,
            daemon: answer,
        },
        &mut JumpClock(std::time::Duration::ZERO),
    )
}

fn versions_of(data: &TestDir) -> PathBuf {
    let cfg = config();
    data_of(data)
        .join(&cfg.product_dir_name)
        .join(&cfg.versions_dir_name)
}

fn activation_history(data: &TestDir) -> Vec<String> {
    let cfg = config();
    let dir = journal::open(&data_of(data).join(&cfg.install_dir_relative)).unwrap();
    journal::completion_details(&dir, &cfg.apply_journal_file, PACKAGE_STEP).unwrap()
}
