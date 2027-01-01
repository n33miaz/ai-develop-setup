//! Plans per-user shortcuts and creates Windows Shell Links during installation.

#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) mod win;

use std::{
    collections::HashSet,
    fmt,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::journal::Locked;

const SHORTCUT_EXTENSION: &str = "lnk";
/// Journal detail of a shortcut about to be removed and created again. While the latest line of
/// the step starts with it, a missing shortcut is an unfinished repair and not a user's deletion.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const REPLACING: &str = "replacing a shortcut whose target does not exist";
/// Follows `REPLACING` and precedes the resolved path of the shortcut being replaced.
const REPLACING_AT: &str = ": destination ";
/// Starts the journal detail, before the receipt, of a shortcut about to take its name. The line is
/// not a completion: it only proves, if the process stops, that the installer made that file.
pub(crate) const CREATING: &str = "creating shortcut ";

/// Precedes the destination of a replacement that ended without a completion: the shortcut is in
/// place.
const ENDED_AT: &str = "replacement ended at destination ";

// A receipt is `volume:id_low:id_high:length:sha256:destination`. Older ones stop at the hash and
// are matched by the file alone.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn destination_of(receipt: &str) -> Option<&str> {
    receipt.splitn(6, ':').nth(5)
}

/// The destination and the remaining text of a replacement line.
fn marker(detail: &str) -> Option<(Option<&str>, &str)> {
    let rest = detail.strip_prefix(REPLACING)?;
    if let Some(named) = rest.strip_prefix(REPLACING_AT) {
        let (destination, text) = named.split_once(": ").unwrap_or((named, ""));
        return Some((Some(destination), text));
    }
    if rest.is_empty() {
        return Some((None, ""));
    }
    rest.strip_prefix(": ").map(|text| (None, text))
}

/// The receipt a line announces. Only the start of its text counts: a destination may contain the
/// same words.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn announcement(detail: &str) -> Option<&str> {
    marker(detail)
        .map_or(detail, |(_, text)| text)
        .strip_prefix(CREATING)
}

/// The replacement under way at `here`, or anywhere without it: `None` when there is none,
/// otherwise its destination. Lines of earlier versions name none and belong to the destination of
/// the completion before them, which is unknown when that one names none either.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn replacement<'a>(
    journal: &'a Locked,
    step: &str,
    here: Option<&str>,
) -> Option<Option<&'a str>> {
    // The destination of each open replacement, and whether its marker named it.
    let mut open: Vec<(Option<&'a str>, bool)> = Vec::new();
    let mut last = None;
    let lines: Vec<_> = journal.results(step).collect();
    for (completed, detail) in lines.into_iter().rev() {
        let other_than = |ended: &str, at: Option<&str>| at.is_some_and(|at| at != ended);
        if completed {
            last = detail.and_then(destination_of);
            match last {
                Some(ended) => open.retain(|&(at, _)| other_than(ended, at)),
                None => open.clear(),
            }
            continue;
        }
        let detail = detail.unwrap_or_default();
        if let Some((named, _)) = marker(detail) {
            let at = named.or(last);
            open.retain(|&(other, _)| other != at);
            open.push((at, named.is_some()));
        } else if let Some(rest) = detail.strip_prefix(ENDED_AT) {
            let ended = rest.split_once(": ").map_or(rest, |(ended, _)| ended);
            open.retain(|&(at, _)| other_than(ended, at));
        } else if announcement(detail).is_none() {
            // A plain failure ends what an earlier version started; it names no destination.
            open.retain(|&(_, named)| named);
        }
    }
    open.into_iter()
        .rev()
        .map(|(at, _)| at)
        .find(|at| here.is_none_or(|here| at.is_none_or(|at| at == here)))
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn replacing_detail(destination: &str) -> String {
    format!("{REPLACING}{REPLACING_AT}{destination}")
}

#[cfg(test)]
pub(crate) fn replacement_under_way(journal: &Locked, step: &str) -> bool {
    replacement(journal, step, None).is_some()
}

/// `text` as the detail of a line that leaves the replacement it belongs to, if any, under way.
/// One line says both, so no stop can separate them.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn unfinished(journal: &Locked, step: &str, here: Option<&str>, text: &str) -> String {
    match replacement(journal, step, here) {
        Some(Some(destination)) => format!("{}: {text}", replacing_detail(destination)),
        Some(None) => format!("{REPLACING}: {text}"),
        None => text.to_owned(),
    }
}

/// `reason` as the detail of a failure that ends the replacement at `destination`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn ended(destination: &str, reason: &str) -> String {
    format!("{ENDED_AT}{destination}: {reason}")
}

/// The detail of a failed creation. Only a shortcut seen in place ends the replacement: if it goes
/// missing later, the user deleted it. One that cannot be checked may still be missing.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn creation_failure(
    journal: &Locked,
    shortcut: &Shortcut,
    here: Option<&str>,
    reason: &str,
) -> String {
    let step = shortcut.step_id();
    if std::fs::symlink_metadata(&shortcut.path).is_err() {
        return unfinished(journal, &step, here, reason);
    }
    match replacement(journal, &step, here) {
        Some(Some(destination)) => ended(destination, reason),
        _ => reason.to_owned(),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ShortcutError {
    Settings(String),
    InvalidName(String),
    RelativeFolder(PathBuf),
    UnsafeTarget(String),
}

impl fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Settings(message) => write!(f, "invalid installer settings: {message}"),
            Self::InvalidName(name) => write!(f, "invalid shortcut name: {name:?}"),
            Self::RelativeFolder(path) => {
                write!(f, "user folder is not absolute: {}", path.display())
            }
            Self::UnsafeTarget(target) => write!(f, "shortcut target is unsafe: {target:?}"),
        }
    }
}

impl std::error::Error for ShortcutError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ShortcutLocation {
    StartMenu,
    Desktop,
}

/// The shortcut switches and name read from `defaults/installer.toml`.
#[derive(Debug, Deserialize)]
pub(crate) struct ShortcutSettings {
    create_start_menu_shortcut: bool,
    create_desktop_shortcut: bool,
    shortcut_name: String,
}

impl ShortcutSettings {
    pub(crate) fn from_installer_toml(input: &str) -> Result<Self, ShortcutError> {
        let settings: Self =
            toml::from_str(input).map_err(|error| ShortcutError::Settings(error.to_string()))?;
        file_name(&settings.shortcut_name)?;
        Ok(settings)
    }
}

/// Per-user folders the caller resolved; the plan never reads the environment.
#[derive(Debug, Clone)]
pub(crate) struct UserFolders {
    pub(crate) start_menu_programs: PathBuf,
    pub(crate) desktop: PathBuf,
    pub(crate) install_root: PathBuf,
}

impl UserFolders {
    fn checked(&self) -> Result<(), ShortcutError> {
        for folder in [&self.start_menu_programs, &self.desktop, &self.install_root] {
            if !folder.is_absolute() {
                return Err(ShortcutError::RelativeFolder(folder.clone()));
            }
        }
        Ok(())
    }

    fn folder(&self, location: ShortcutLocation) -> &Path {
        match location {
            ShortcutLocation::StartMenu => &self.start_menu_programs,
            ShortcutLocation::Desktop => &self.desktop,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shortcut {
    pub(crate) location: ShortcutLocation,
    pub(crate) path: PathBuf,
    pub(crate) target: PathBuf,
}

impl Shortcut {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn is_missing(&self) -> bool {
        std::fs::symlink_metadata(&self.path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    pub(crate) fn step_id(&self) -> String {
        let location = match self.location {
            ShortcutLocation::StartMenu => "start_menu",
            ShortcutLocation::Desktop => "desktop",
        };
        format!(
            "shortcut:{location}:{}",
            self.path
                .file_name()
                .expect("planned file name")
                .to_string_lossy()
        )
    }
}

/// What the installer records after creating a shortcut: where, and its file name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ShortcutRecord {
    pub(crate) location: ShortcutLocation,
    pub(crate) file_name: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ShortcutPlan {
    pub(crate) shortcuts: Vec<Shortcut>,
}

impl ShortcutPlan {
    #[cfg(test)]
    pub(crate) fn records(&self) -> Vec<ShortcutRecord> {
        self.shortcuts
            .iter()
            .filter_map(|shortcut| {
                let file_name = shortcut.path.file_name()?.to_str()?.to_owned();
                Some(ShortcutRecord {
                    location: shortcut.location,
                    file_name,
                })
            })
            .collect()
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct RemovalPlan {
    pub(crate) remove: Vec<PathBuf>,
    pub(crate) rejected: Vec<ShortcutRecord>,
}

/// `target_relative` is a `/`-separated path inside the install root.
pub(crate) fn plan_shortcuts(
    settings: &ShortcutSettings,
    folders: &UserFolders,
    target_relative: &str,
) -> Result<ShortcutPlan, ShortcutError> {
    folders.checked()?;
    let mut plan = ShortcutPlan::default();
    let wanted = [
        (
            ShortcutLocation::StartMenu,
            settings.create_start_menu_shortcut,
        ),
        (ShortcutLocation::Desktop, settings.create_desktop_shortcut),
    ];
    if wanted.iter().all(|(_, enabled)| !enabled) {
        return Ok(plan);
    }
    let target = target_inside(&folders.install_root, target_relative)?;
    let file_name = file_name(&settings.shortcut_name)?;
    for (location, _) in wanted.iter().filter(|(_, enabled)| *enabled) {
        plan.shortcuts.push(Shortcut {
            location: *location,
            path: folders.folder(*location).join(&file_name),
            target: target.clone(),
        });
    }
    Ok(plan)
}

/// Lists only recorded shortcuts; an entry that does not resolve to a plain
/// file name directly inside its folder is rejected instead of removed.
pub(crate) fn plan_removal(
    recorded: &[ShortcutRecord],
    folders: &UserFolders,
) -> Result<RemovalPlan, ShortcutError> {
    folders.checked()?;
    let mut plan = RemovalPlan::default();
    let mut seen = HashSet::new();
    for record in recorded {
        if !seen.insert(record) {
            continue;
        }
        let stem = record
            .file_name
            .strip_suffix(&format!(".{SHORTCUT_EXTENSION}"));
        match stem.map(file_name) {
            Some(Ok(_)) => plan
                .remove
                .push(folders.folder(record.location).join(&record.file_name)),
            _ => plan.rejected.push(record.clone()),
        }
    }
    Ok(plan)
}

fn file_name(name: &str) -> Result<String, ShortcutError> {
    let valid = crate::verify::safe_relative_path(name)
        && !name.contains(|ch: char| ch.is_control() || "/<>\"|?*".contains(ch));
    if valid {
        Ok(format!("{name}.{SHORTCUT_EXTENSION}"))
    } else {
        Err(ShortcutError::InvalidName(name.into()))
    }
}

fn target_inside(root: &Path, relative: &str) -> Result<PathBuf, ShortcutError> {
    let valid = crate::verify::safe_relative_path(relative)
        && !relative.contains(|ch: char| ch.is_control() || "<>\"|?*".contains(ch));
    if !valid {
        return Err(ShortcutError::UnsafeTarget(relative.into()));
    }
    Ok(relative
        .split('/')
        .fold(root.to_path_buf(), |path, segment| path.join(segment)))
}

#[cfg(test)]
mod tests;
