//! Composes the [`Workspace`] with the graph scan and writes the `record.graph.v1`
//! document of one folder.

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    path::{self, Component, Path, PathBuf},
};

use ads_core::{
    cli_login::is_config_dir,
    gate::AbsPath,
    graph::{
        DEFAULT_POLICY, GraphPolicy,
        scan::{DEFAULT_SCAN_POLICY, Place, ScanPolicy, Skipped, Tree, scan},
        to_record_graph_v1,
    },
};

use crate::Workspace;

pub const USAGE: &str = "usage: ads-graph-export <folder> [--out <new file>] \
    [--graph-policy <toml>] [--scan-policy <toml>] [--cli-profile <absolute folder>]...";

const CLI_FOLDER: &str = "an AI CLI folder";
const MAX_LINKS: usize = 40;

#[derive(Default)]
struct Args {
    folder: Option<PathBuf>,
    out: Option<PathBuf>,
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
    // Every path is judged before any of them is opened.
    let cli = |path: &Path| is_cli_folder(path, &profiles).then_some(CLI_FOLDER);
    for path in [&args.graph_policy, &args.scan_policy, &args.out]
        .into_iter()
        .flatten()
    {
        authorize(path, &cli)?;
    }
    let graph_policy = policy(
        "--graph-policy",
        args.graph_policy.as_deref(),
        DEFAULT_POLICY,
        |text| GraphPolicy::from_toml(text).map_err(|error| error.message().to_owned()),
    )?;
    let scan_policy = policy(
        "--scan-policy",
        args.scan_policy.as_deref(),
        DEFAULT_SCAN_POLICY,
        |text| ScanPolicy::from_toml(text).map_err(|error| error.message().to_owned()),
    )?;
    let (tree, root) = open(&args.folder.ok_or(USAGE)?, &profiles, &scan_policy)?;
    let place = Place {
        root: &root,
        cli_profiles: &profiles,
    };
    let scanned = scan(&graph_policy, &scan_policy, place, &tree);
    let record = to_record_graph_v1(&scanned.graph)
        .map_err(|error| format!("the graph does not fit record.graph.v1: {error}"))?;
    let mut document = serde_json::to_string(&record).map_err(|error| error.to_string())?;
    document.push('\n');

    match &args.out {
        Some(path) => create_private(path)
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
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<T, String> {
    let read = path.map(fs::read_to_string).transpose();
    let text = read.map_err(|error: io::Error| format!("{flag}: {error}"))?;
    parse(text.as_deref().unwrap_or(default)).map_err(|error| format!("{flag}: {error}"))
}

/// The folder as given and, when it resolves elsewhere, where it resolves to.
fn spellings(profile: &Path) -> Result<Vec<AbsPath>, String> {
    let refused = || "--cli-profile takes an absolute folder path".to_owned();
    // `AbsPath` takes the syntax of any platform; only this one's names a folder here.
    let local = profile.to_str().filter(|_| profile.is_absolute());
    let given = local.and_then(|text| AbsPath::parse(text).ok());
    let mut spellings = vec![given.ok_or_else(refused)?];
    if let Ok(found) = fs::canonicalize(profile) {
        spellings.push(absolute(&found).ok_or_else(refused)?);
    }
    Ok(spellings)
}

/// Refuses `path` when `excluded` names it, or where a link on its way leads.
/// Each step is judged by its text before it is looked up.
fn authorize(path: &Path, excluded: &dyn Fn(&Path) -> Option<&'static str>) -> Result<(), String> {
    let unusable = || format!("{} cannot be resolved", path.display());
    let judge = |at: &Path| match excluded(at) {
        Some(why) => Err(format!("{} is in {why}", path.display())),
        None => Ok(()),
    };
    let mut rest = path::absolute(path).map_err(|_| unusable())?;
    judge(&rest)?;
    let mut links = 0;
    let at = 'resolve: loop {
        let mut at = PathBuf::new();
        let mut parts = rest.components();
        while let Some(part) = parts.next() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => _ = at.pop(),
                Component::Prefix(_) | Component::RootDir => at.push(part),
                Component::Normal(name) => {
                    at.push(name);
                    judge(&at)?;
                    let Ok(metadata) = fs::symlink_metadata(&at) else {
                        break 'resolve at;
                    };
                    if metadata.is_symlink() {
                        links += 1;
                        if links > MAX_LINKS {
                            return Err(unusable());
                        }
                        let target = fs::read_link(&at).map_err(|_| unusable())?;
                        at.pop();
                        rest = at.join(target).join(parts.as_path());
                        continue 'resolve;
                    }
                }
            }
        }
        break at;
    };
    // What the text does not show, such as a short name of Windows.
    match at.ancestors().find_map(|part| fs::canonicalize(part).ok()) {
        Some(found) => judge(&found),
        None => Ok(()),
    }
}

/// The tree of a folder and its root with every link above it resolved. A folder
/// that is itself a link is refused, and so is a folder of an AI CLI or one
/// named as a secret.
fn open(
    folder: &Path,
    cli_profiles: &[AbsPath],
    rules: &ScanPolicy,
) -> Result<(Workspace, AbsPath), String> {
    let refused = || format!("{} is not a folder that can be listed", folder.display());
    // Drops a trailing separator, which would make the check follow a link.
    let folder_itself: PathBuf = folder.components().collect();
    authorize(&folder_itself, &|path| {
        if is_cli_folder(path, cli_profiles) {
            return Some(CLI_FOLDER);
        }
        is_secret_folder(path, rules).then_some("a secret folder")
    })?;
    let metadata = fs::symlink_metadata(&folder_itself).map_err(|_| refused())?;
    if !metadata.is_dir() {
        return Err(refused());
    }
    let found = fs::canonicalize(&folder_itself).map_err(|_| refused())?;
    let root = absolute(&found).ok_or_else(refused)?;
    let tree = Workspace::new(PathBuf::from(root.to_string()));
    tree.list("", 0).ok_or_else(refused)?;
    Ok((tree, root))
}

/// Whether the scan would skip any folder on the way, were it listed from above.
fn is_secret_folder(path: &Path, rules: &ScanPolicy) -> bool {
    path.components().any(|part| match part {
        Component::Normal(name) => name.to_str().is_some_and(|name| rules.is_secret(name)),
        _ => false,
    })
}

/// Judges an absolute path by its text, touching nothing on disk.
fn is_cli_folder(given: &Path, cli_profiles: &[AbsPath]) -> bool {
    let mut collapsed = PathBuf::new();
    for part in given.components() {
        // A `..` would drop the name before it, so each name is judged here.
        if part.as_os_str().to_str().is_some_and(is_config_dir) {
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
