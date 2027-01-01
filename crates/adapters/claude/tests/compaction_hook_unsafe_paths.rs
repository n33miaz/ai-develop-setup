//! Network paths, pipes and paths that cannot be resolved, which the hook must not follow.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use ads_adapter_claude::compaction_hook::{self, Settings, Unchanged};
use common::{Sandbox, payload};
#[cfg(windows)]
use common::{answer, assert_unchanged, finish, without_git_variables};

#[cfg(unix)]
fn make_pipe(path: &Path) {
    let _ = fs::remove_file(path);
    let made = Command::new("mkfifo").arg(path).status();
    assert!(made.unwrap().success());
}

/// Opened for both, a pipe does not wait, and whoever waits for its other end goes on.
#[cfg(unix)]
fn release_pipe(path: &Path) {
    drop(fs::File::options().read(true).write(true).open(path));
}

/// Reading a pipe waits for its other end.
#[cfg(unix)]
#[test]
fn a_pipe_in_the_place_of_a_file_of_git_is_not_read() {
    let sandbox = Sandbox::new("pipe");
    let pipe = sandbox.root.join("open/.git/config");
    make_pipe(&pipe);
    // It lets a program that opens the pipe go on, so that the test fails instead of waiting.
    let writer = {
        let pipe = pipe.clone();
        std::thread::spawn(move || drop(fs::OpenOptions::new().write(true).open(pipe)))
    };
    sandbox.unchanged("git log", "open", "Folder");
    release_pipe(&pipe);
    writer.join().unwrap();
}

/// The entry changes all the time, so in some of the runs it does between any two steps of the hook.
#[cfg(unix)]
#[test]
fn a_file_that_becomes_a_pipe_while_it_is_checked_does_not_hold_the_hook() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let sandbox = Sandbox::new("swapped");
    let at = |name: &str| sandbox.root.join(name);
    fs::write(at("file"), "").unwrap();
    make_pipe(&at("pipe"));
    let stop = AtomicBool::new(false);
    let (sender, ended) = std::sync::mpsc::channel();
    let in_time = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(SeqCst) {
                for name in ["file", "pipe"] {
                    let _ = fs::remove_file(at("next"));
                    fs::hard_link(at(name), at("next")).unwrap();
                    fs::rename(at("next"), at("open/.git/config")).unwrap();
                }
            }
        });
        scope.spawn(|| {
            for _ in 0..500 {
                if !stop.load(SeqCst) {
                    sandbox.call("git log", "open");
                }
            }
            sender.send(()).unwrap();
        });
        let in_time = ended
            .recv_timeout(std::time::Duration::from_secs(60))
            .is_ok();
        stop.store(true, SeqCst);
        release_pipe(&at("pipe"));
        in_time
    });
    assert!(in_time, "the hook waited for the pipe");
}

/// The options are read first, so the compactor is a program when its path is checked and something
/// else when its hash is. `ls` does not depend on the variables of git of who runs the tests.
#[test]
fn a_compactor_replaced_after_the_options_are_read_is_not_run() {
    let answer_after = |name: &str, replace: fn(&Path)| {
        let sandbox = Sandbox::new(name);
        let compactor = sandbox.root.join("compactor");
        let args = sandbox.args().into_iter().map(str::to_owned);
        let settings = Settings::from_args(args).unwrap();
        replace(&compactor);
        let input = payload("ls", &sandbox.path("open")).to_string();
        let (sender, answered) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            sender.send(compaction_hook::answer(input.as_bytes(), &settings))
        });
        let answer = answered.recv_timeout(std::time::Duration::from_secs(20));
        answer.expect("the hook waited for the compactor")
    };
    assert!(answer_after("replaced-same", |_| {}).is_ok());
    let changed = answer_after("replaced-text", |path| {
        fs::write(path, "#!/bin/sh\n").unwrap();
    });
    assert_eq!(changed, Err(Unchanged::Compactor));
    let missing = answer_after("replaced-missing", |path| fs::remove_file(path).unwrap());
    assert_eq!(missing, Err(Unchanged::Compactor));
    #[cfg(unix)]
    assert_eq!(
        answer_after("replaced-pipe", make_pipe),
        Err(Unchanged::Compactor)
    );
}

#[test]
fn a_network_path_in_a_file_of_git_is_not_contacted() {
    let sandbox = Sandbox::new("network-pointer");
    for path in [
        r"/\localhost\ads-missing\objects",
        r"\/localhost/ads-missing/objects",
        r"\\localhost\ads-missing\objects",
        "//localhost/ads-missing/objects",
    ] {
        sandbox.write("open/.git/objects/info/alternates", path);
        sandbox.unchanged("git log", "open", "Folder");
    }
    sandbox.write("open/.git/objects/info/alternates", "");
    sandbox.rewritten("git log", "open");
}

/// The link is broken, so following it would find nothing and let the command be rewritten.
#[test]
fn a_link_to_a_network_path_is_not_followed() {
    let sandbox = Sandbox::new("network-link");
    let share = Path::new("//localhost/ads-missing");
    let place = sandbox.root.join("open/share");
    let _ = fs::remove_dir(&place).or_else(|_| fs::remove_file(&place));
    #[cfg(unix)]
    std::os::unix::fs::symlink(share, &place).unwrap();
    #[cfg(windows)]
    {
        const PRIVILEGE_NOT_HELD: i32 = 1314;
        let share = share.to_str().unwrap().replace('/', r"\");
        if let Err(error) = std::os::windows::fs::symlink_dir(share, &place) {
            assert_eq!(error.raw_os_error(), Some(PRIVILEGE_NOT_HELD));
            eprintln!("skipped: this account cannot create symbolic links");
            return;
        }
    }
    sandbox.unchanged("git status", "open", "Folder");
    sandbox.unchanged("ls share", "open", "Folder");
}

#[test]
fn a_network_path_in_the_value_of_an_option_is_not_contacted() {
    let sandbox = Sandbox::new("option-network");
    for command in [
        "git log -O//server/share/order",
        "git log --format=//server/share/out",
        "git log topic://server/share/file",
        "git -C sub log -O//server/share/order",
    ] {
        sandbox.unchanged(command, "open", "Folder");
    }
}

/// The hook runs in `open/sub`, where each of these paths leads to the repository in `open/kept`.
/// Git starts from the folder that has the file, and reads another one.
#[cfg(windows)]
#[test]
fn a_path_that_depends_on_the_current_folder_of_the_hook_stops_the_rewrite() {
    let sandbox = Sandbox::new("partial-path");
    sandbox.git_folder("open/kept/.git", "[core]\n\tbare = false\n");
    let whole = sandbox.path("open/kept/.git");
    let (drive, rooted) = whole.split_at(2);
    let without_root = format!("{drive}../kept/.git");
    for (name, start) in [
        ("open/case/.git/objects/info/alternates", ""),
        ("open/case/.git/commondir", ""),
        ("open/case/.git/worktrees/wt/gitdir", ""),
        ("open/file/.git", "gitdir: "),
    ] {
        let cwd = name.split("/.git").next().unwrap();
        let call = |path: &str| {
            let _ = fs::remove_dir_all(sandbox.root.join("open/case"));
            sandbox.git_folder("open/case/.git", "[core]\n\tbare = false\n");
            sandbox.write(name, &format!("{start}{path}\n"));
            let mut hook = Command::new(env!("CARGO_BIN_EXE_ads-compaction-hook"));
            without_git_variables(&mut hook);
            hook.args(sandbox.args());
            hook.current_dir(sandbox.root.join("open/sub"));
            let input = payload("git log", &sandbox.path(cwd)).to_string();
            finish(&mut hook, input.as_bytes())
        };
        answer(&call(&whole));
        for path in [&without_root, rooted, &rooted.replace('\\', "/")] {
            eprintln!("{name}: {path}");
            assert_unchanged(&call(path), "Folder");
        }
    }
}

#[test]
fn a_folder_that_cannot_be_resolved_changes_nothing() {
    let sandbox = Sandbox::new("unresolved");
    sandbox.unchanged("ls", "open/missing", "Folder");
    sandbox.unchanged("ls //server/share", "open", "Folder");
}
