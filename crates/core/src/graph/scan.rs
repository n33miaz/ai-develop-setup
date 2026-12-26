//! Walks a workspace through the [`Tree`] port and turns it into the graph.
//! What may be listed or read is decided here; the disk belongs to the caller.

use std::{borrow::Cow, collections::VecDeque};

use serde::{Deserialize, Deserializer, de};

use super::{
    Entry, FileKind, Graph, GraphPolicy, LinkKind, Reference, ScopedPath, Source, Target, bounded,
    build_counted,
};
use crate::cli_login::{is_config_dir, is_credential_file};
use crate::gate::AbsPath;

pub const DEFAULT_SCAN_POLICY: &str = include_str!("../../../../defaults/graph-scan.toml");

const SECRET_MARKERS: &[&str] = &["secret", "credential", "password", "passwd", "token"];
const SECRET_EXTENSIONS: &[&str] = &[
    "env", "pem", "key", "pfx", "p12", "ppk", "kdbx", "jks", "keystore", "gpg", "asc",
];
const SECRET_PREFIXES: &[&str] = &[".env", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];
#[rustfmt::skip]
const SECRET_NAMES: &[&str] = &[
    ".ssh", ".aws", ".gnupg", ".azure", ".kube", ".docker",
    ".npmrc", ".netrc", "_netrc", ".pypirc",
];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanPolicy {
    #[serde(deserialize_with = "bounded::<_, 1, 64>")]
    max_depth: usize,
    #[serde(deserialize_with = "bounded::<_, 1, 100_000>")]
    max_entries: usize,
    #[serde(deserialize_with = "file_bytes")]
    max_file_bytes: u64,
    text_extensions: Vec<String>,
    skip_folders: Vec<String>,
    #[serde(deserialize_with = "markers")]
    extra_secret_markers: Vec<String>,
    report_folders: Vec<String>,
    decision_folders: Vec<String>,
}

fn file_bytes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    bounded::<_, 0, 1_048_576>(deserializer).map(|bytes| bytes as u64)
}

/// An empty marker would be in every name.
fn markers<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let markers = Vec::<String>::deserialize(deserializer)?;
    match markers.iter().any(String::is_empty) {
        true => Err(de::Error::custom("a secret marker must not be empty")),
        false => Ok(markers),
    }
}

impl ScanPolicy {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    fn is_secret(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        let extension = name.rsplit_once('.').map(|(_, extension)| extension);
        SECRET_NAMES.contains(&name.as_str())
            || SECRET_PREFIXES.iter().any(|p| name.starts_with(p))
            || extension.is_some_and(|e| SECRET_EXTENSIONS.contains(&e))
            || SECRET_MARKERS.iter().any(|m| name.contains(m))
            || self
                .extra_secret_markers
                .iter()
                .any(|m| name.contains(&m.to_lowercase()))
    }

    fn is_text(&self, name: &str) -> bool {
        name.rsplit_once('.').is_some_and(|(_, extension)| {
            self.text_extensions
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
    }

    fn kind_of(&self, path: &str) -> FileKind {
        let under = |folders: &[String]| {
            let mut parts = path.split('/').rev().skip(1);
            parts.any(|part| folders.iter().any(|f| f.eq_ignore_ascii_case(part)))
        };
        if under(&self.decision_folders) {
            FileKind::Decision
        } else if under(&self.report_folders) {
            FileKind::Report
        } else {
            FileKind::File
        }
    }
}

/// Where the workspace is, to keep the scan out of the folders of the AI CLIs.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    /// The root of the [`Tree`], with any link above it already resolved.
    pub root: &'a AbsPath,
    /// The configured profile folders of the AI CLIs, wherever they are.
    pub cli_profiles: &'a [AbsPath],
}

impl Place<'_> {
    fn is_cli_root(&self) -> bool {
        self.root.components().iter().any(|c| is_config_dir(c)) || self.in_profile("")
    }

    fn in_profile(&self, path: &str) -> bool {
        let names: Vec<String> = path
            .split('/')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        let path = self.root.join(&names);
        self.cli_profiles
            .iter()
            .any(|profile| path.is_loosely_within(profile))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedKind {
    File,
    Folder,
}

#[derive(Clone, Debug)]
pub struct Listed {
    pub name: String,
    pub kind: ListedKind,
    /// Seconds since the Unix epoch.
    pub date: Option<i64>,
    pub size: Option<u64>,
}

/// What a folder holds, as far as the limit let the listing go.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub entries: Vec<Listed>,
    /// Names of the entries left out of `entries`: links, things that are neither
    /// a file nor a folder, and entries without readable metadata.
    pub left_out: Vec<String>,
    /// Entries looked at, the ones left out of `entries` included.
    pub examined: usize,
    /// Entries without a readable name or metadata. Links are not among them.
    pub unreadable: usize,
    /// Whether the listing stopped at the limit with something left.
    pub more: bool,
}

/// Read-only view of a workspace. Paths are relative, `/`-separated, and empty
/// for the root. An implementation must not follow links, only name them.
pub trait Tree {
    /// Looks at no more than `limit` entries, in any order. `None` when the
    /// folder cannot be listed.
    fn list(&self, folder: &str, limit: usize) -> Option<Listing>;
    /// `None` when the file is unreadable, not UTF-8 or longer than `max_bytes`.
    fn read(&self, path: &str, max_bytes: u64) -> Option<String>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Secret files (kept as metadata, never read) and folders (never listed),
    /// and folders whose listing shows the login of an AI CLI (left out whole).
    pub secrets: usize,
    pub unreadable: usize,
    /// Folders not listed, or listed only in part, because of a limit.
    pub over_limit: usize,
}

#[derive(Debug, Default)]
pub struct Scan {
    pub graph: Graph,
    pub skipped: Skipped,
}

enum Cited {
    File(String),
    Name(String),
    Github(String),
}

/// The first `limit` citations of one file and how many came after them.
#[derive(Default)]
struct Citations {
    kept: Vec<(LinkKind, Cited)>,
    limit: usize,
    over: usize,
}

impl Citations {
    fn add(&mut self, cited: Option<(LinkKind, Cited)>) {
        if self.kept.len() < self.limit {
            self.kept.extend(cited);
        } else {
            self.over += usize::from(cited.is_some());
        }
    }
}

struct Found {
    path: String,
    is_folder: bool,
    date: Option<i64>,
    size: Option<u64>,
    cited: Citations,
}

pub fn scan(policy: &GraphPolicy, rules: &ScanPolicy, place: Place<'_>, tree: &dyn Tree) -> Scan {
    let mut skipped = Skipped::default();
    let found = walk(policy, rules, place, tree, &mut skipped);
    let references: Vec<Vec<Reference<'_>>> = found
        .iter()
        .map(|file| {
            file.cited
                .kept
                .iter()
                .map(|(kind, cited)| Reference {
                    kind: *kind,
                    target: match cited {
                        Cited::File(path) => Target::File(path),
                        Cited::Name(name) => Target::FileName(name),
                        Cited::Github(id) => Target::Github(id),
                    },
                })
                .collect()
        })
        .collect();
    let entries: Vec<Entry<'_>> = found
        .iter()
        .zip(&references)
        .map(|(file, references)| Entry {
            source: match file.is_folder {
                true => Source::Folder { path: &file.path },
                false => Source::File {
                    path: &file.path,
                    kind: rules.kind_of(&file.path),
                },
            },
            date: file.date,
            size: file.size,
            references,
        })
        .collect();
    Scan {
        graph: build_counted(
            policy,
            entries.iter().zip(found.iter().map(|file| file.cited.over)),
        ),
        skipped,
    }
}

fn walk(
    policy: &GraphPolicy,
    rules: &ScanPolicy,
    place: Place<'_>,
    tree: &dyn Tree,
    skipped: &mut Skipped,
) -> Vec<Found> {
    let mut found = Vec::new();
    if place.is_cli_root() {
        skipped.secrets += 1;
        return found;
    }
    let mut folders = VecDeque::from([(String::new(), 0)]);
    let mut budget = rules.max_entries;
    while let Some((folder, depth)) = folders.pop_front() {
        if budget == 0 {
            skipped.over_limit += 1;
            continue;
        }
        let Some(listing) = tree.list(&folder, budget) else {
            skipped.unreadable += 1;
            continue;
        };
        skipped.unreadable += listing.unreadable;
        let mut listed = listing.entries;
        let partial = listing.more || listed.len() > budget;
        listed.truncate(budget);
        let seen = listed.len() + listing.left_out.len();
        budget = budget.saturating_sub(listing.examined.max(seen));
        skipped.over_limit += usize::from(partial);
        // A profile may have any name: a credential file in it gives it away,
        // even as a link or without readable metadata.
        let mut names = listed.iter().map(|item| &item.name);
        if names.any(|n| is_credential_file(n))
            || listing.left_out.iter().any(|n| is_credential_file(n))
        {
            skipped.secrets += 1;
            continue;
        }
        if !folder.is_empty() {
            found.push(Found {
                path: folder.clone(),
                is_folder: true,
                date: None,
                size: None,
                cited: Citations::default(),
            });
        }
        listed.sort_by(|a, b| a.name.cmp(&b.name));
        for item in listed {
            if item.name.contains(['/', '\\']) {
                skipped.unreadable += 1;
                continue;
            }
            let is_folder = item.kind == ListedKind::Folder;
            if is_folder
                && rules
                    .skip_folders
                    .iter()
                    .any(|skip| skip.eq_ignore_ascii_case(&item.name))
            {
                continue;
            }
            let path = match folder.as_str() {
                "" => item.name.clone(),
                parent => format!("{parent}/{}", item.name),
            };
            // A path the scope cannot judge is neither listed nor read.
            let Some(scoped) = policy.scoped_path(&path) else {
                skipped.unreadable += 1;
                continue;
            };
            let mut file = Found {
                path,
                is_folder,
                date: item.date,
                size: item.size,
                cited: Citations::default(),
            };
            if matches!(scoped, ScopedPath::Opaque { .. }) {
                // Handed to the builder as is: it collapses into the opaque node.
                found.push(file);
                continue;
            }
            let secret = rules.is_secret(&item.name)
                || is_config_dir(&item.name)
                || place.in_profile(&file.path);
            skipped.secrets += usize::from(secret);
            if is_folder {
                match () {
                    () if secret => {}
                    () if depth + 1 < rules.max_depth => folders.push_back((file.path, depth + 1)),
                    () => skipped.over_limit += 1,
                }
                continue;
            }
            // The part not listed could hold the file that gives a profile away.
            let readable = !secret && !partial;
            if readable && rules.max_file_bytes > 0 && rules.is_text(&item.name) {
                match tree.read(&file.path, rules.max_file_bytes) {
                    Some(text) => {
                        let limit = policy.limits.max_references_per_entry;
                        file.cited = references(&file.path, &text, limit);
                    }
                    None => skipped.unreadable += 1,
                }
            }
            found.push(file);
        }
    }
    found
}

struct Fence {
    mark: char,
    length: usize,
    /// Nothing after the mark, so it may close a block.
    bare: bool,
}

impl Fence {
    fn closes(&self, opening: &Self) -> bool {
        self.bare && self.mark == opening.mark && self.length >= opening.length
    }
}

/// The mark that opens or closes a code block, when the line is one.
fn fence(line: &str) -> Option<Fence> {
    let line = line.trim();
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = line.trim_start_matches(mark);
    let length = line.len() - rest.len();
    let inline = mark == '`' && rest.contains('`');
    (length >= 3 && !inline).then_some(Fence {
        mark,
        length,
        bare: rest.is_empty(),
    })
}

/// What a code block is inside of, from the outermost.
enum Container {
    Quote,
    /// A list item and the column, counted from the container around it, where
    /// its text starts.
    Item(usize),
}

struct Block {
    inside: Vec<Container>,
    opening: Fence,
}

/// Takes the marks of quotes and list items off the start of a line without tabs.
fn containers(line: &str) -> (Vec<Container>, &str) {
    const MAX_NESTED: usize = 32;
    let mut inside = Vec::new();
    let mut rest = line;
    while inside.len() < MAX_NESTED {
        let text = rest.trim_start_matches(' ');
        if let Some(quoted) = text.strip_prefix('>') {
            rest = quoted.strip_prefix(' ').unwrap_or(quoted);
            inside.push(Container::Quote);
        } else if let Some(item) = item_text(text) {
            inside.push(Container::Item(rest.len() - item.len()));
            rest = item;
        } else {
            break;
        }
    }
    (inside, rest)
}

/// The text of a list item. More than four spaces after the mark make it
/// indented code.
fn item_text(line: &str) -> Option<&str> {
    let after = line.strip_prefix(['-', '*', '+']).or_else(|| {
        let after = line.trim_start_matches(|c: char| c.is_ascii_digit());
        let digits = line.len() - after.len();
        let after = after.strip_prefix(['.', ')'])?;
        (1..=9).contains(&digits).then_some(after)
    })?;
    let text = after.trim_start_matches(' ');
    (1..=4)
        .contains(&(after.len() - text.len()))
        .then_some(text)
}

/// The part of a line that belongs to the containers of an open block; `None`
/// when one of them has ended, and the block with it.
fn within<'a>(line: &'a str, inside: &[Container]) -> Option<&'a str> {
    let mut rest = line;
    for container in inside {
        let text = rest.trim_start_matches(' ');
        rest = match container {
            Container::Quote => {
                let quoted = text.strip_prefix('>')?;
                quoted.strip_prefix(' ').unwrap_or(quoted)
            }
            Container::Item(_) if text.is_empty() => text,
            Container::Item(column) if rest.len() - text.len() >= *column => &rest[*column..],
            Container::Item(_) => return None,
        };
    }
    Some(rest)
}

/// Turns tabs into spaces up to the next multiple of four, as Markdown does.
fn without_tabs(line: &str) -> Cow<'_, str> {
    if !line.contains('\t') {
        return Cow::Borrowed(line);
    }
    let mut spaced = String::with_capacity(line.len() + 8);
    let mut column = 0;
    for c in line.chars() {
        let width = if c == '\t' { 4 - column % 4 } else { 1 };
        match c {
            '\t' => spaced.extend(std::iter::repeat_n(' ', width)),
            c => spaced.push(c),
        }
        column += width;
    }
    Cow::Owned(spaced)
}

/// Markdown links, cited paths and names, and pull request or issue mentions.
/// Fenced code blocks are examples, not citations.
fn references(source: &str, text: &str, limit: usize) -> Citations {
    let mut cited = Citations {
        limit,
        ..Citations::default()
    };
    let mut open: Option<Block> = None;
    for line in text.lines() {
        let spaced = without_tabs(line);
        if let Some(block) = &open {
            let content = within(&spaced, &block.inside);
            let closed = content
                .and_then(fence)
                .is_some_and(|fence| fence.closes(&block.opening));
            let ended = content.is_none();
            if closed || ended {
                open = None;
            }
            if !ended {
                continue;
            }
        }
        let (inside, content) = containers(&spaced);
        if let Some(opening) = fence(content) {
            open = Some(Block { inside, opening });
            continue;
        }
        let mut prose = String::new();
        for (position, part) in line.split('`').enumerate() {
            if position % 2 == 1 {
                cited.add(code_span(part));
            } else {
                prose.push_str(part);
                prose.push(' ');
            }
        }
        let mut rest = prose.as_str();
        while let Some((before, after)) = rest.split_once("](") {
            plain(before, &mut cited);
            rest = match destination(after) {
                Some((target, after)) => {
                    cited.add(link(source, &target));
                    after
                }
                None => after,
            };
        }
        plain(rest, &mut cited);
    }
    cited
}

fn plain(text: &str, cited: &mut Citations) {
    let edge = |c: char| !c.is_alphanumeric();
    for word in text.split_whitespace() {
        cited.add(github(word.trim_matches(edge)).map(|id| (LinkKind::Github, Cited::Github(id))));
    }
}

fn github(word: &str) -> Option<String> {
    if let Some(rest) = word
        .strip_prefix("https://github.com/")
        .or_else(|| word.strip_prefix("http://github.com/"))
    {
        let mut parts = rest.split(['/', '#', '?']);
        let (owner, name, kind, number) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        return matches!(kind, "pull" | "issues")
            .then(|| format!("{owner}/{name}#{number}"))
            .filter(|id| super::github_id(id, id.len()).is_some());
    }
    super::github_id(word, word.len()).map(|_| word.to_owned())
}

/// The target of a link and the text after its closing parenthesis, from the
/// text after the opening one. Every refusal comes early enough to keep a line
/// full of openings linear.
fn destination(text: &str) -> Option<(String, &str)> {
    const MAX_NESTED: usize = 32;
    let text = text.trim_start();
    let (angled, text) = match text.strip_prefix('<') {
        Some(inner) => (true, inner),
        None => (false, text),
    };
    let mut target = String::new();
    let mut nested = 0;
    let mut chars = text.char_indices().peekable();
    let mut end = text.len();
    while let Some((position, c)) = chars.next() {
        match c {
            '\\' => {
                if let Some((_, escaped)) = chars.next_if(|(_, c)| c.is_ascii_punctuation()) {
                    target.push(escaped);
                    continue;
                }
            }
            '<' if angled => return None,
            '>' if angled => {
                end = position + 1;
                break;
            }
            _ if angled => {}
            '(' if nested == MAX_NESTED => return None,
            '(' => nested += 1,
            ')' if nested > 0 => nested -= 1,
            c if c == ')' || c.is_whitespace() => {
                end = position;
                break;
            }
            _ => {}
        }
        target.push(c);
    }
    if nested > 0 {
        return None;
    }
    let rest = after_title(text[end..].trim_start())?;
    Some((target, rest.strip_prefix(')')?))
}

/// Skips the optional title of a link, quoted or in parentheses.
fn after_title(text: &str) -> Option<&str> {
    let close = match text.chars().next()? {
        mark @ ('"' | '\'') => mark,
        '(' => ')',
        _ => return Some(text),
    };
    let mut escaped = false;
    for (position, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == close => return Some(text[position + 1..].trim_start()),
            '(' if close == ')' => return None,
            _ => {}
        }
    }
    None
}

fn link(source: &str, target: &str) -> Option<(LinkKind, Cited)> {
    if let Some(id) = github(target) {
        return Some((LinkKind::Github, Cited::Github(id)));
    }
    let path = target.split(['#', '?']).next()?.replace("%20", " ");
    if path.is_empty() || path.contains(':') {
        return None;
    }
    let base = match path.starts_with('/') {
        true => "",
        false => source.rsplit_once('/').map_or("", |(folder, _)| folder),
    };
    Some((LinkKind::Link, Cited::File(resolve(base, &path)?)))
}

fn code_span(span: &str) -> Option<(LinkKind, Cited)> {
    if span.is_empty() || span.contains(char::is_whitespace) || span.contains("://") {
        return None;
    }
    if let Some(id) = github(span) {
        return Some((LinkKind::Github, Cited::Github(id)));
    }
    if span.contains(['/', '\\']) {
        let path = resolve("", &span.replace('\\', "/"))?;
        return Some((LinkKind::Path, Cited::File(path)));
    }
    let (stem, extension) = span.rsplit_once('.')?;
    let named = !stem.is_empty()
        && (1..=8).contains(&extension.len())
        && extension.chars().all(|c| c.is_ascii_alphanumeric());
    named.then(|| (LinkKind::Name, Cited::Name(span.to_owned())))
}

/// Applies `.` and `..` to a relative path; `None` when it leaves the workspace.
fn resolve(base: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_no_citation_over_the_limit() {
        for one in ["[a](a.md)\n", "`a/b.md`\n", "`a.md`\n", "owner/repo#1\n"] {
            let cited = references("index.md", &one.repeat(5), 2);
            assert_eq!((cited.kept.len(), cited.over), (2, 3), "{one}");
        }
    }
}
