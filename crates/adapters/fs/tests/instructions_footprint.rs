//! What `apply` leaves in the tool folder, and who may read what it writes.

mod common;
mod instructions_support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ads_adapter_fs::instructions::{Change, Error, Step};
use ads_core::gate::Decision;
use common::Sandbox;
use instructions_support::{BLOCK_V1, BLOCK_V2, DAY, allow, claude};

#[cfg(unix)]
#[test]
fn the_copy_is_private_to_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new("instructions-copy-mode");
    let (file, targets) = claude(&sandbox);
    fs::write(&file, BLOCK_V1).unwrap();
    let applied = targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();
    let mode = fs::metadata(applied.backup.unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// A created file is private to its owner; a replaced one keeps the mode it had.
#[cfg(unix)]
#[test]
fn a_created_file_is_private_and_a_replaced_one_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new("instructions-file-mode");
    let (file, targets) = claude(&sandbox);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

    targets
        .apply(&targets.plan(&file, BLOCK_V1).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(mode(&file), 0o600, "created");

    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(mode(&file), 0o644, "replaced");
}

#[cfg(windows)]
fn sddl(path: &Path) -> String {
    use std::process::Command;
    let script = format!("(Get-Acl -LiteralPath '{}').Sddl", path.display());
    // A module path inherited from a newer PowerShell breaks `Get-Acl` in this one.
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{error}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The copy takes nothing the folder grants others; the file written keeps its own access
/// list, the one it had before.
#[cfg(windows)]
#[test]
fn the_copy_takes_no_access_from_the_folder_and_the_file_keeps_its_own() {
    use std::process::Command;
    let sandbox = Sandbox::new("instructions-access-list");
    let (file, targets) = claude(&sandbox);
    // Everyone may read what is created in the folder from now on.
    let granted = Command::new("icacls")
        .arg(file.parent().unwrap())
        .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
        .output()
        .unwrap();
    assert!(granted.status.success(), "{granted:?}");
    fs::write(&file, BLOCK_V1).unwrap();
    let before = sddl(&file);
    assert!(before.contains(";WD)"), "{before}");

    let applied = targets
        .apply(&targets.plan(&file, BLOCK_V2).unwrap(), DAY, allow)
        .unwrap();

    let copy = sddl(&applied.backup.unwrap());
    assert!(copy.contains("D:P") && !copy.contains(";WD)"), "{copy}");
    assert_eq!(sddl(&file), before);
}

/// The names of `dir`, without opening any of its entries.
fn entry_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A process stopped in the middle of `apply` (here a panic in the gate, which runs no
/// cleanup, as a killed process runs none) leaves in the tool folder only the instructions
/// file and its copies: never a file that a later run could not find without listing it.
#[test]
fn an_interrupted_apply_leaves_no_other_file_in_the_folder() {
    let sandbox = Sandbox::new("instructions-interrupted");
    let (file, targets) = claude(&sandbox);
    let before = format!("mine\n{BLOCK_V1}\n");
    fs::write(&file, &before).unwrap();
    let plan = targets.plan(&file, BLOCK_V2).unwrap();

    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        targets.apply(&plan, DAY, |step| match step {
            Step::Backup { .. } => panic!("the process stops here"),
            _ => Decision::Allowed,
        })
    }));

    assert!(stopped.is_err());
    assert_eq!(entry_names(file.parent().unwrap()), ["CLAUDE.md"]);
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
}

/// Files the tool keeps next to its instructions file, each one closed to the test process
/// while `apply` runs: opening one to read or write fails, so touching it fails the run.
struct Sentinels {
    dir: PathBuf,
    kept: BTreeMap<String, (Vec<u8>, SystemTime)>,
    #[cfg(windows)]
    held: Vec<fs::File>,
}

const SENTINELS: [&str; 3] = [".credentials.json", "settings.json", "AGENTS.override.md"];

impl Sentinels {
    fn put(dir: &Path) -> Self {
        let mut kept = BTreeMap::new();
        for name in SENTINELS {
            let path = dir.join(name);
            fs::write(&path, format!("sentinel {name}")).unwrap();
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            kept.insert(name.to_owned(), (fs::read(&path).unwrap(), modified));
        }
        let mut sentinels = Self {
            dir: dir.to_path_buf(),
            kept,
            #[cfg(windows)]
            held: Vec::new(),
        };
        sentinels.close();
        sentinels
    }

    #[cfg(windows)]
    fn close(&mut self) {
        use std::os::windows::fs::OpenOptionsExt;
        for name in SENTINELS {
            let held = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(self.dir.join(name))
                .unwrap();
            self.held.push(held);
        }
    }

    #[cfg(unix)]
    fn close(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for name in SENTINELS {
            fs::set_permissions(self.dir.join(name), fs::Permissions::from_mode(0o000)).unwrap();
        }
    }

    /// Opens them again and says whether each one still has its bytes and its time.
    fn intact(mut self) -> bool {
        #[cfg(windows)]
        self.held.clear();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in SENTINELS {
                fs::set_permissions(self.dir.join(name), fs::Permissions::from_mode(0o600))
                    .unwrap();
            }
        }
        let now: BTreeMap<_, _> = SENTINELS
            .iter()
            .map(|name| {
                let path = self.dir.join(name);
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                (name.to_string(), (fs::read(&path).unwrap(), modified))
            })
            .collect();
        std::mem::take(&mut self.kept) == now
    }
}

/// The sentinel of ADR 0031: across create, append, replace, an unchanged plan, a file changed
/// after the plan and a refused gate, nothing in the folder but the instructions file and its
/// copies is opened, written or left behind.
#[test]
fn nothing_but_the_file_and_its_copies_is_touched_in_the_folder() {
    let sandbox = Sandbox::new("instructions-sentinel");
    let (file, targets) = claude(&sandbox);
    let dir = file.parent().unwrap().to_path_buf();
    let sentinels = Sentinels::put(&dir);
    let expected = |extra: &[&str]| {
        let mut names: Vec<String> = SENTINELS.iter().map(|name| name.to_string()).collect();
        names.extend(extra.iter().map(|name| name.to_string()));
        names.sort();
        names
    };

    targets
        .apply(&targets.plan(&file, BLOCK_V1).unwrap(), DAY, allow)
        .unwrap();
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md"]), "create");

    let unchanged = targets.plan(&file, BLOCK_V1).unwrap();
    assert_eq!(unchanged.change(), Change::Unchanged);
    targets.apply(&unchanged, DAY, allow).unwrap();
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md"]), "unchanged");

    let replace = targets.plan(&file, BLOCK_V2).unwrap();
    let refused = targets.apply(&replace, DAY, |_| Decision::Denied);
    assert!(matches!(refused, Err(Error::NotAuthorized)), "{refused:?}");
    let backup_refused = targets.apply(&replace, DAY, |step| match step {
        Step::Backup { .. } => Decision::Denied,
        _ => Decision::Allowed,
    });
    assert!(matches!(backup_refused, Err(Error::NotAuthorized)));
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md"]), "refused");

    fs::write(&file, format!("edited\n{BLOCK_V1}\n")).unwrap();
    let changed = targets.apply(&replace, DAY, allow);
    assert!(matches!(changed, Err(Error::Changed)), "{changed:?}");
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md"]), "changed");

    let replace = targets.plan(&file, BLOCK_V2).unwrap();
    targets.apply(&replace, DAY, allow).unwrap();
    let copy = "CLAUDE.md.antes-2026-12-03";
    assert_eq!(entry_names(&dir), expected(&["CLAUDE.md", copy]), "replace");

    fs::write(&file, "no markers\n").unwrap();
    let append = targets.plan(&file, BLOCK_V2).unwrap();
    assert_eq!(append.change(), Change::Append);
    targets.apply(&append, DAY, allow).unwrap();
    let second = "CLAUDE.md.antes-2026-12-03-2";
    assert_eq!(
        entry_names(&dir),
        expected(&["CLAUDE.md", copy, second]),
        "append"
    );

    assert!(sentinels.intact());
    assert!(sandbox.sentinel_is_intact());
}
