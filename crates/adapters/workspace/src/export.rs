//! Composes the [`Workspace`] with the graph scan and writes the `record.graph.v1`
//! document of one folder.

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, ErrorKind, Write},
    path::{self, Component, Path, PathBuf},
};

use ads_core::{
    cli_login::{is_config_dir, is_credential_file},
    gate::AbsPath,
    graph::{
        DEFAULT_POLICY, GraphPolicy,
        scan::{
            DEFAULT_SCAN_POLICY, MemoryStore, Place, ScanPolicy, Skipped, Tree, scan_with_memory,
        },
        to_record_graph_v1,
    },
};

use crate::Workspace;

pub const USAGE: &str = "usage: ads-graph-export <folder> [--out <new file>] \
    [--memory <folder>] [--graph-policy <toml>] [--scan-policy <toml>] [--cli-profile <absolute folder>]...";

const CLI_FOLDER: &str = "an AI CLI folder";
const SECRET: &str = "a secret folder or file";
const MAX_LINKS: usize = 40;

#[derive(Default)]
struct Args {
    folder: Option<PathBuf>,
    out: Option<PathBuf>,
    memory: Option<PathBuf>,
    graph_policy: Option<PathBuf>,
    scan_policy: Option<PathBuf>,
    cli_profiles: Vec<PathBuf>,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Option<Args> {
    let mut parsed = Args::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let slot = match arg.to_str() {
            Some("--out") => &mut parsed.out,
            Some("--memory") => &mut parsed.memory,
            Some("--graph-policy") => &mut parsed.graph_policy,
            Some("--scan-policy") => &mut parsed.scan_policy,
            Some("--cli-profile") => {
                parsed.cli_profiles.push(args.next()?.into());
                continue;
            }
            Some(flag) if flag.starts_with('-') => return None,
            _ if parsed.folder.is_none() => {
                parsed.folder = Some(arg.into());
                continue;
            }
            _ => return None,
        };
        if slot.replace(args.next()?.into()).is_some() {
            return None;
        }
    }
    parsed.folder.is_some().then_some(parsed)
}

/// Writes the document to `--out`, or to `stdout`. What the scan skipped goes to
/// `notes`, since the record has no field for it.
pub fn run(
    args: impl IntoIterator<Item = OsString>,
    stdout: &mut dyn Write,
    notes: &mut dyn Write,
) -> Result<(), String> {
    let args = parse(args).ok_or(USAGE)?;
    let mut profiles = Vec::new();
    for profile in &args.cli_profiles {
        profiles.extend(spellings(profile)?);
    }
    // The fixed rules judge the file that may add to them; the result judges the rest.
    let fixed_rules =
        ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).map_err(|error| error.message().to_owned())?;
    let scan_policy = policy(
        "--scan-policy",
        args.scan_policy.as_deref(),
        DEFAULT_SCAN_POLICY,
        Guard {
            cli_profiles: &profiles,
            rules: &fixed_rules,
        },
        |text| ScanPolicy::from_toml(text).map_err(|error| error.message().to_owned()),
    )?;
    let guard = Guard {
        cli_profiles: &profiles,
        rules: &scan_policy,
    };
    let out = args.out.as_deref();
    let target = out
        .map(|path| guard.authorize(path, Use::NewFile))
        .transpose()?;
    let graph_policy = policy(
        "--graph-policy",
        args.graph_policy.as_deref(),
        DEFAULT_POLICY,
        guard,
        |text| GraphPolicy::from_toml(text).map_err(|error| error.message().to_owned()),
    )?;
    let (tree, root) = open(&args.folder.ok_or(USAGE)?, guard)?;
    let place = Place {
        root: &root,
        cli_profiles: &profiles,
    };
    let pages = args
        .memory
        .map(|folder| open(&folder, guard).map_err(|error| format!("--memory: {error}")))
        .transpose()?;
    let memory = pages.as_ref().map(|(tree, root)| MemoryStore {
        place: Place {
            root,
            cli_profiles: &profiles,
        },
        tree,
    });
    // Inside one another, the pages would get around the opaque folders.
    if memory.is_some_and(|store| store.place.overlaps(&place)) {
        return Err("--memory must be a folder apart from the workspace".to_owned());
    }
    let scanned = scan_with_memory(&graph_policy, &scan_policy, place, &tree, memory);
    let record = to_record_graph_v1(&scanned.graph)
        .map_err(|error| format!("the graph does not fit record.graph.v1: {error}"))?;
    let mut document = serde_json::to_string(&record).map_err(|error| error.to_string())?;
    document.push('\n');

    match out.zip(target) {
        Some((path, target)) => create_private(&target)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?
            .write_all(document.as_bytes())
            .map_err(|error| format!("{} is incomplete: {error}", path.display()))?,
        None => stdout
            .write_all(document.as_bytes())
            .and_then(|()| stdout.flush())
            .map_err(|error| format!("cannot write the document: {error}"))?,
    }
    note(scanned.skipped, notes);
    Ok(())
}

/// A new file that, on Unix, only its owner can read.
fn create_private(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn policy<T>(
    flag: &str,
    path: Option<&Path>,
    default: &str,
    guard: Guard<'_>,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<T, String> {
    let read = |path| {
        let found = guard.authorize(path, Use::Policy)?;
        // Opening a pipe would wait for a writer.
        match fs::symlink_metadata(&found) {
            Ok(metadata) if metadata.is_file() => {
                fs::read_to_string(&found).map_err(|error| error.to_string())
            }
            Ok(_) => Err(format!("{} is not a regular file", path.display())),
            Err(error) => Err(error.to_string()),
        }
    };
    let text = path.map(read).transpose();
    text.and_then(|text| parse(text.as_deref().unwrap_or(default)))
        .map_err(|error| format!("{flag}: {error}"))
}

/// The folder as given and, when it resolves elsewhere, where it resolves to.
fn spellings(profile: &Path) -> Result<Vec<AbsPath>, String> {
    let refused = || "--cli-profile takes an absolute folder path".to_owned();
    // `AbsPath` takes the syntax of any platform; only this one's names a folder here.
    let local = profile.to_str().filter(|_| profile.is_absolute());
    let given = local.and_then(|text| AbsPath::parse(text).ok());
    let mut spellings = vec![given.ok_or_else(refused)?];
    match fs::canonicalize(profile) {
        Ok(found) => spellings.push(absolute(&found).ok_or_else(refused)?),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(format!("--cli-profile cannot be resolved: {error}")),
    }
    Ok(spellings)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Folder,
    Policy,
    NewFile,
}

/// What no path of the command may be or go through.
#[derive(Clone, Copy)]
struct Guard<'a> {
    cli_profiles: &'a [AbsPath],
    rules: &'a ScanPolicy,
}

impl Guard<'_> {
    fn authorize(self, path: &Path, purpose: Use) -> Result<PathBuf, String> {
        self.resolve(path, purpose, &|at| fs::canonicalize(at))
    }

    /// Where `path` leads, the only spelling to open: the one given may lead elsewhere.
    /// Each part is judged by its text before it is looked up, and by its full name
    /// before anything in it is. A part that cannot be looked up refuses the path.
    fn resolve(
        self,
        path: &Path,
        purpose: Use,
        full_name: &dyn Fn(&Path) -> io::Result<PathBuf>,
    ) -> Result<PathBuf, String> {
        let unusable = || match purpose {
            Use::Folder => format!("{} is not a folder that can be listed", path.display()),
            _ => format!("{} cannot be resolved", path.display()),
        };
        let judge = |at: &Path| match self.excluded(at) {
            Some(why) => Err(format!("{} is in {why}", path.display())),
            None => Ok(()),
        };
        let named = |at: &Path| {
            let found = full_name(at).map_err(|_| unusable())?;
            judge(&found).map(|()| found)
        };
        let mut rest = path::absolute(path).map_err(|_| unusable())?;
        judge(&rest)?;
        let mut links = 0;
        'resolve: loop {
            let mut at = PathBuf::new();
            let mut parts = rest.components();
            while let Some(part) = parts.next() {
                let name = match part {
                    Component::CurDir => continue,
                    Component::ParentDir => {
                        at.pop();
                        continue;
                    }
                    Component::Prefix(_) => {
                        at.push(part);
                        continue;
                    }
                    Component::RootDir => {
                        at.push(part);
                        // A drive letter of Windows can stand for a folder.
                        at = named(&at)?;
                        continue;
                    }
                    Component::Normal(name) => name.to_string_lossy(),
                };
                at.push(part);
                judge(&at)?;
                // A stream of Windows is content of the file named before the colon.
                if cfg!(windows) && name.contains(':') {
                    return Err(unusable());
                }
                let creates = purpose == Use::NewFile && parts.as_path().as_os_str().is_empty();
                let metadata = match fs::symlink_metadata(&at) {
                    Ok(metadata) => metadata,
                    Err(error) if creates && error.kind() == ErrorKind::NotFound => return Ok(at),
                    Err(_) => return Err(unusable()),
                };
                if !metadata.is_symlink() {
                    at = named(&at)?;
                    continue;
                }
                if creates {
                    // Not followed: the exclusive creation refuses the link itself.
                    return Ok(at);
                }
                links += 1;
                // The full name of a link with a short one cannot be asked for.
                if links > MAX_LINKS || (cfg!(windows) && name.contains('~')) {
                    return Err(unusable());
                }
                let target = fs::read_link(&at).map_err(|_| unusable())?;
                at.pop();
                rest = at.join(target).join(parts.as_path());
                continue 'resolve;
            }
            return Ok(at);
        }
    }

    /// Judges an absolute path by its text, touching nothing on disk.
    fn excluded(self, path: &Path) -> Option<&'static str> {
        if is_cli_folder(path, self.cli_profiles) {
            return Some(CLI_FOLDER);
        }
        let secret = path.components().any(|part| {
            let name = part.as_os_str().to_string_lossy();
            matches!(part, Component::Normal(_))
                && (is_credential_file(&name) || self.rules.is_secret(&name))
        });
        secret.then_some(SECRET)
    }
}

/// The tree of a folder and its root with every link above it resolved. A folder
/// that is itself a link is refused, and so is one the guard excludes.
fn open(folder: &Path, guard: Guard<'_>) -> Result<(Workspace, AbsPath), String> {
    let refused = || format!("{} is not a folder that can be listed", folder.display());
    // Drops a trailing separator, which would make the check follow a link.
    let folder_itself: PathBuf = folder.components().collect();
    let found = guard.authorize(&folder_itself, Use::Folder)?;
    let metadata = fs::symlink_metadata(&folder_itself).map_err(|_| refused())?;
    if !metadata.is_dir() {
        return Err(refused());
    }
    let root = absolute(&found).ok_or_else(refused)?;
    let tree = Workspace::new(PathBuf::from(root.to_string()));
    tree.list("", 0).ok_or_else(refused)?;
    Ok((tree, root))
}

/// By its text alone, as [`Guard::excluded`].
fn is_cli_folder(given: &Path, cli_profiles: &[AbsPath]) -> bool {
    let mut collapsed = PathBuf::new();
    for part in given.components() {
        // A `..` would drop the name before it, so each name is judged here.
        if is_config_dir(&part.as_os_str().to_string_lossy()) {
            return true;
        }
        match part {
            Component::ParentDir => _ = collapsed.pop(),
            part => collapsed.push(part),
        }
    }
    match absolute(&collapsed) {
        Some(root) => Place {
            root: &root,
            cli_profiles,
        }
        .is_cli_root(),
        // A path the profiles cannot be compared with, such as a short name.
        None => !cli_profiles.is_empty(),
    }
}

/// Without the verbatim prefix of Windows, which the core reads as a device path.
fn absolute(resolved: &Path) -> Option<AbsPath> {
    let text = resolved.to_str()?;
    let plain = text
        .strip_prefix(r"\\?\")
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'));
    AbsPath::parse(plain.unwrap_or(text)).ok()
}

fn note(skipped: Skipped, notes: &mut dyn Write) {
    if skipped != Skipped::default() {
        let _ = writeln!(
            notes,
            "ads-graph-export: skipped: {} secret, {} unreadable, {} over limit",
            skipped.secrets, skipped.unreadable, skipped.over_limit
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Never one that already exists: the caller deletes the folder with all it holds.
    fn new_folder(name: &str) -> PathBuf {
        let base = std::env::temp_dir();
        let mut next = 0_u64;
        loop {
            let folder = base.join(format!("{name}-{}-{next}", std::process::id()));
            match fs::create_dir(&folder) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => next += 1,
                made => return made.map(|()| folder).expect("folder"),
            }
        }
    }

    #[test]
    fn a_test_folder_never_reuses_one_that_already_exists() {
        let existing = new_folder("export-existing");
        let kept = existing.join("kept.txt");
        fs::write(&kept, "kept").expect("file");
        let made = new_folder("export-existing");
        assert_ne!(made, existing);
        fs::remove_dir_all(&made).expect("removed");
        assert_eq!(fs::read_to_string(&kept).expect("kept"), "kept");
        fs::remove_dir_all(&existing).expect("removed");
    }

    /// Stands for a short name of Windows: only the full name shows the login folder.
    #[test]
    fn asks_for_the_full_name_of_a_part_before_looking_into_it() {
        let root = new_folder("export-short");
        let short = root.join("CODEX-~1");
        fs::create_dir(&short).expect("folder");
        fs::write(root.join("plain.toml"), "").expect("file");
        // Followed, this child would lead out of the login folder.
        std::os::unix::fs::symlink("../plain.toml", short.join("child")).expect("link");
        let rules = ScanPolicy::from_toml(DEFAULT_SCAN_POLICY).expect("rules");
        let guard = Guard {
            cli_profiles: &[],
            rules: &rules,
        };
        let full_name = |at: &Path| {
            let found = fs::canonicalize(at)?;
            Ok(match found.ends_with("CODEX-~1") {
                true => found.with_file_name(".codex-work"),
                false => found,
            })
        };
        let results = [
            (short.join("child"), Use::Policy),
            (short.join("missing"), Use::Policy),
            (short.join("missing"), Use::NewFile),
            (short.clone(), Use::Folder),
        ]
        .map(|(path, purpose)| guard.resolve(&path, purpose, &full_name));
        fs::remove_dir_all(&root).expect("removed");
        for result in results {
            let error = result.expect_err("refused");
            assert!(error.contains(CLI_FOLDER), "{error}");
        }
    }
}
