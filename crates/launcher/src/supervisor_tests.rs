use super::*;
use ads_private_dir as private;
use serde_json::Value;
use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

#[path = "supervisor_tests/control_folder.rs"]
mod control_folder;
#[path = "supervisor_tests/publication.rs"]
mod publication;
#[path = "supervisor_tests/readiness.rs"]
mod readiness;
#[path = "supervisor_tests/retry_policy.rs"]
mod retry_policy;
#[path = "supervisor_tests/shell.rs"]
mod shell;
#[path = "supervisor_tests/signals.rs"]
mod signals;
#[path = "supervisor_tests/window_close.rs"]
mod window_close;

thread_local! {
    pub(super) static CHILD_SPAWN_ATTEMPTS: Cell<usize> = const { Cell::new(0) };
}

static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn test_dir_name(stamp: u128) -> String {
    let counter = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("launcher-test-{}-{stamp}-{counter}", std::process::id())
}

#[test]
fn folders_created_in_parallel_with_the_same_timestamp_do_not_collide() {
    // A current stamp keeps folders left by earlier runs out of the way.
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..16)
            .map(|_| scope.spawn(|| TestDir::with_stamp(stamp)))
            .collect();
        // Every folder stays alive until all of them exist.
        let dirs: Vec<_> = handles.into_iter().map(|handle| handle.join()).collect();
        assert!(dirs.iter().all(Result::is_ok));
    });
}

fn run(
    config: &Config,
    control: &Path,
    daemon: Command,
    host: Command,
    shell: Option<Command>,
) -> io::Result<()> {
    super::run(config, control, daemon, host, shell, SystemTime::now())
}

pub(crate) struct TestDir(pub(crate) PathBuf);

impl TestDir {
    pub(crate) fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Self::with_stamp(stamp)
    }

    fn with_stamp(stamp: u128) -> Self {
        let path = Self::scratch_root().join(test_dir_name(stamp));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        private::create_dir(&path, &Identity::current().unwrap()).unwrap();
        Self(path)
    }

    pub(crate) fn scratch_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join(".test-tmp")
    }
}

fn config() -> Config {
    let mut config = Config::load(None).unwrap();
    config.poll_ms = 5;
    config.restart_initial_ms = 20;
    config.restart_max_ms = 40;
    config.crash_window_ms = 600_000;
    config.crash_window_limit = 3;
    config.shell_close_timeout_ms = 200;
    config
}

fn fixture(stop: Option<&Path>) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "supervisor::tests::child_fixture"]);
    if let Some(stop) = stop {
        command.env("ADS_LAUNCHER_TEST_RELEASE", stop);
    }
    command.stdout(Stdio::null()).stderr(Stdio::null());
    command
}

#[test]
fn child_fixture() {
    if let Some(path) = std::env::var_os("ADS_LAUNCHER_TEST_RELEASE") {
        wait_for_release(Path::new(&path));
    }
}

fn until<T>(mut condition: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(result) = condition() {
            return result;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "condition timed out"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

const ALONE_TEST: &str = "ADS_LAUNCHER_TEST_ALONE";
const ALONE_DIR: &str = "ADS_LAUNCHER_TEST_ALONE_DIR";

/// Runs the test `name` again in a process of its own and returns its folder there. A child
/// started by another test thread holds a copy of a released lock until it execs, so a test
/// that locks the same folder twice must not share its process. `verify` rechecks the
/// folder from here, which also proves the body ran.
fn alone(name: &str, verify: impl FnOnce(&Path)) -> Option<TestDir> {
    if std::env::var_os(ALONE_TEST).is_some_and(|value| value == name) {
        let dir = std::env::var_os(ALONE_DIR).expect("folder of the test");
        return Some(TestDir(PathBuf::from(dir)));
    }
    let dir = TestDir::new();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--test-threads", "1"])
        .env(ALONE_TEST, name)
        .env(ALONE_DIR, &dir.0)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{name} failed alone:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    verify(&dir.0);
    None
}

/// Runs `body` as an elevated session, whose new files belong to Administrators.
pub(crate) fn as_administrator<T>(body: impl FnOnce() -> T) -> T {
    let user = Identity::current().unwrap().user;
    SESSION.with(|session| {
        *session.borrow_mut() = Some(Identity {
            user,
            default_owner: "S-1-5-32-544".into(),
        });
    });
    let result = body();
    SESSION.with(|session| session.borrow_mut().take());
    result
}

/// Grants every account of the machine full access to `path`; on a folder, also to what
/// is created inside, as an inherited open list would.
pub(crate) fn open_to_everyone(path: &Path) {
    #[cfg(windows)]
    {
        let rule = if path.is_dir() {
            "*S-1-1-0:(OI)(CI)F"
        } else {
            "*S-1-1-0:F"
        };
        icacls(path, &["/grant", rule]);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o777)).unwrap();
    }
}

#[cfg(windows)]
fn icacls(path: &Path, args: &[&str]) {
    let status = Command::new("icacls")
        .arg(path)
        .args(args)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

/// A folder link `link -> target`: a junction on Windows (no privilege needed), a symbolic link elsewhere.
pub(crate) fn folder_link(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        // `mklink` reads `/` as an option: hand it backslashes only.
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(native(link))
            .arg(native(target))
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// Another process that may add files to `folder`: the control folder check tolerates the handle,
/// but an open that shares only reading fails with a sharing violation (32) until it is dropped.
#[cfg(windows)]
pub(crate) fn hold_folder(folder: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ADD_FILE, FILE_FLAG_BACKUP_SEMANTICS, SYNCHRONIZE,
    };

    fs::OpenOptions::new()
        .access_mode(FILE_ADD_FILE.0 | SYNCHRONIZE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(folder)
        .unwrap()
}

fn state_value(path: &Path) -> Option<Value> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

fn wait_for_release(path: &Path) {
    let start = Instant::now();
    while !path.is_file() && start.elapsed() < Duration::from_secs(120) {
        thread::sleep(Duration::from_millis(5));
    }
}

fn window_lock(path: &Path) -> File {
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .unwrap()
}
