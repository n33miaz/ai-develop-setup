//! Walks a workspace through the [`Tree`] port and turns it into the graph.
//! What may be listed or read is decided here; the disk belongs to the caller.

use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    ops::Range,
};

use ads_contracts::RecordQueueTaskV3;
use serde::{Deserialize, Deserializer, de};

use super::{
    Entry, FileKind, Graph, GraphPolicy, LinkKind, Reference, ScopedPath, Source, Target, bounded,
    build_counted,
};
use crate::cli_login::{is_config_dir, is_credential_file};
use crate::gate::AbsPath;
use crate::timestamp::epoch_seconds;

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

    /// Whether a file or folder of this name stays out of the scan.
    pub fn is_secret(&self, name: &str) -> bool {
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
    /// Whether the root is a folder of an AI CLI, by its path alone.
    pub fn is_cli_root(&self) -> bool {
        self.root.components().iter().any(|c| is_config_dir(c)) || self.in_profile("")
    }

    /// Whether one of the two roots is the other or is inside it.
    pub fn overlaps(&self, other: &Place<'_>) -> bool {
        self.root.is_loosely_within(other.root) || other.root.is_loosely_within(self.root)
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
    /// Secret files (never read or included) and folders (never listed),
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
    /// A `[[name]]` of a memory page, until the name is matched to a page.
    Wiki(String),
    Memory(String),
}

/// The first `limit` citations of one file and how many came after them.
#[derive(Default)]
pub(super) struct Citations {
    kept: Vec<(LinkKind, Cited)>,
    limit: usize,
    over: usize,
}

impl Citations {
    /// The citations that are paths, not bare names or mentions.
    pub(super) fn files(&self) -> impl Iterator<Item = (LinkKind, &str)> {
        self.kept.iter().filter_map(|(kind, cited)| match cited {
            Cited::File(path) => Some((*kind, path.as_str())),
            Cited::Name(_) | Cited::Github(_) | Cited::Wiki(_) | Cited::Memory(_) => None,
        })
    }

    fn references(&self) -> Vec<Reference<'_>> {
        self.kept
            .iter()
            .map(|(kind, cited)| Reference {
                kind: *kind,
                target: match cited {
                    Cited::File(path) => Target::File(path),
                    Cited::Name(name) => Target::FileName(name),
                    Cited::Github(id) => Target::Github(id),
                    Cited::Memory(path) => Target::Memory(path),
                    // A name no single page has is not a path: it stays unresolved.
                    Cited::Wiki(_) => Target::Memory(""),
                },
            })
            .collect()
    }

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
    /// The `name` in the front matter of a memory page.
    title: Option<String>,
}

/// A folder of agent memory pages. The caller keeps it apart from the workspace,
/// whose opaque folders do not apply to it.
#[derive(Clone, Copy)]
pub struct MemoryStore<'a> {
    pub place: Place<'a>,
    pub tree: &'a dyn Tree,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    Workspace,
    Memory,
}

pub fn scan(policy: &GraphPolicy, rules: &ScanPolicy, place: Place<'_>, tree: &dyn Tree) -> Scan {
    scan_with_memory(policy, rules, place, tree, None)
}

/// [`scan`] plus the pages of a memory store, under the same rules and with its
/// own `max_entries`. Pages come after the workspace under the node limit.
pub fn scan_with_memory(
    policy: &GraphPolicy,
    rules: &ScanPolicy,
    place: Place<'_>,
    tree: &dyn Tree,
    memory: Option<MemoryStore<'_>>,
) -> Scan {
    scan_with_tasks(policy, rules, place, tree, memory, &QueueTasks::default())
}

/// A list of `record.queue-task.v3`, as the scan takes it.
#[derive(Debug, Default)]
pub struct QueueTasks(Vec<RecordQueueTaskV3>);

impl QueueTasks {
    /// The error has only the position: its full message may quote a private title.
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map(Self).map_err(|error| {
            let (line, column) = (error.line(), error.column());
            format!("not a list of queue task records, at line {line} column {column}")
        })
    }
}

/// [`scan_with_memory`] plus the tasks of the queue, which come after the pages
/// under the node limit. A task is dated by its creation; its title is read for
/// citations, as text at the workspace root, and does not go into the graph.
pub fn scan_with_tasks(
    policy: &GraphPolicy,
    rules: &ScanPolicy,
    place: Place<'_>,
    tree: &dyn Tree,
    memory: Option<MemoryStore<'_>>,
    tasks: &QueueTasks,
) -> Scan {
    let tasks = &tasks.0;
    let mut skipped = Skipped::default();
    let found = walk(policy, rules, place, tree, Content::Workspace, &mut skipped);
    let mut pages = memory.map_or_else(Vec::new, |store| {
        let content = Content::Memory;
        walk(
            policy,
            rules,
            store.place,
            store.tree,
            content,
            &mut skipped,
        )
    });
    // A page is a text file; other files and folders are not nodes.
    pages.retain(|file| {
        let name = file.path.rsplit('/').next().unwrap_or_default();
        !file.is_folder && rules.is_text(name)
    });
    point_at_pages(&mut pages);
    let titles: Vec<Citations> = tasks
        .iter()
        .map(|task| {
            let title = task.title.as_ref().map_or("", |title| title.as_str());
            let limit = policy.limits.max_references_per_entry;
            citations("", title, limit, Content::Workspace)
        })
        .collect();
    let references: Vec<Vec<Reference<'_>>> = found
        .iter()
        .chain(&pages)
        .map(|file| file.cited.references())
        .chain(titles.iter().map(Citations::references))
        .collect();
    let mut entries: Vec<Entry<'_>> = found
        .iter()
        .chain(&pages)
        .zip(&references)
        .enumerate()
        .map(|(position, (file, references))| Entry {
            source: match file.is_folder {
                _ if position >= found.len() => Source::Memory { path: &file.path },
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
    let task_references = &references[entries.len()..];
    entries.extend(
        tasks
            .iter()
            .zip(task_references)
            .map(|(task, references)| Entry {
                source: Source::Task {
                    id: task.id.as_str(),
                    path: None,
                },
                date: epoch_seconds(task.created_at.as_str()),
                size: None,
                references,
            }),
    );
    let over = found.iter().chain(&pages).map(|file| &file.cited);
    Scan {
        graph: build_counted(
            policy,
            entries
                .iter()
                .zip(over.chain(&titles).map(|cited| cited.over)),
        ),
        skipped,
    }
}

fn walk(
    policy: &GraphPolicy,
    rules: &ScanPolicy,
    place: Place<'_>,
    tree: &dyn Tree,
    kind: Content,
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
        let seen = listed.len() + listing.left_out.len();
        let allowed = budget;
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
        listed.truncate(allowed);
        if !folder.is_empty() {
            found.push(Found {
                path: folder.clone(),
                is_folder: true,
                date: None,
                size: None,
                cited: Citations::default(),
                title: None,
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
                title: None,
            };
            // Opaque folders are of the workspace; a memory page is judged by the other rules.
            if kind == Content::Workspace && matches!(scoped, ScopedPath::Opaque { .. }) {
                // Handed to the builder as is: it collapses into the opaque node.
                found.push(file);
                continue;
            }
            let secret = rules.is_secret(&item.name)
                || is_config_dir(&item.name)
                || place.in_profile(&file.path);
            skipped.secrets += usize::from(secret);
            // The part not listed could hold the file that gives a profile away.
            if is_folder {
                match () {
                    () if secret => {}
                    () if !partial && depth + 1 < rules.max_depth => {
                        folders.push_back((file.path, depth + 1))
                    }
                    () => skipped.over_limit += 1,
                }
                continue;
            }
            let readable = !secret && !partial;
            if readable && rules.max_file_bytes > 0 && rules.is_text(&item.name) {
                match tree.read(&file.path, rules.max_file_bytes) {
                    Some(text) => {
                        let limit = policy.limits.max_references_per_entry;
                        file.cited = citations(&file.path, &text, limit, kind);
                        if kind == Content::Memory {
                            file.title = front_matter_name(&text);
                        }
                    }
                    None => skipped.unreadable += 1,
                }
            }
            if !secret {
                found.push(file);
            }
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

/// The line without the spaces before its mark. More than three make it
/// indented code, where nothing is a mark.
fn unindented(line: &str) -> Option<&str> {
    let text = line.trim_start_matches(' ');
    (line.len() - text.len() <= 3).then_some(text)
}

/// The mark that opens or closes a code block, when the line is one.
fn fence(line: &str) -> Option<Fence> {
    let line = unindented(line)?.trim_end();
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

/// What a line is inside of, from the outermost.
enum Container {
    Quote,
    /// A list item and the column, counted from the container around it, where
    /// its text starts.
    Item(usize),
}

/// Takes the marks of quotes and list items off the start of a line without
/// tabs, and adds them to what it is inside of.
fn containers<'a>(line: &'a str, inside: &mut Vec<Container>) -> &'a str {
    const MAX_NESTED: usize = 32;
    let mut rest = line;
    while inside.len() < MAX_NESTED {
        let Some(text) = unindented(rest) else {
            break;
        };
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
    rest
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

/// How many of the containers go on in this line, from the outermost, and the
/// part of the line inside them.
fn within<'a>(line: &'a str, inside: &[Container]) -> (usize, &'a str) {
    let mut rest = line;
    for (held, container) in inside.iter().enumerate() {
        let text = rest.trim_start_matches(' ');
        let inner = match container {
            Container::Quote => unindented(rest)
                .and_then(|text| text.strip_prefix('>'))
                .map(|quoted| quoted.strip_prefix(' ').unwrap_or(quoted)),
            Container::Item(_) if text.is_empty() => Some(text),
            Container::Item(column) => {
                (rest.len() - text.len() >= *column).then(|| &rest[*column..])
            }
        };
        let Some(inner) = inner else {
            return (held, rest);
        };
        rest = inner;
    }
    (inside.len(), rest)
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

/// Points the links of memory pages at other pages: a Markdown link by its path,
/// a `[[name]]` by the file stem or front matter name that only one page has.
/// Cited paths and names still point at the workspace.
fn point_at_pages(pages: &mut [Found]) {
    let mut names: HashMap<String, Option<String>> = HashMap::new();
    for page in pages.iter() {
        let file = page.path.rsplit('/').next().unwrap_or_default();
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        for name in [Some(stem), page.title.as_deref()].into_iter().flatten() {
            names
                .entry(name.to_owned())
                .and_modify(|known| {
                    if known.as_deref() != Some(page.path.as_str()) {
                        *known = None;
                    }
                })
                .or_insert_with(|| Some(page.path.clone()));
        }
    }
    for (kind, cited) in pages.iter_mut().flat_map(|page| &mut page.cited.kept) {
        match cited {
            Cited::File(path) if *kind == LinkKind::Link => {
                *cited = Cited::Memory(std::mem::take(path));
            }
            Cited::Wiki(name) => {
                if let Some(Some(path)) = names.get(name.as_str()) {
                    *cited = Cited::Memory(path.clone());
                }
            }
            _ => {}
        }
    }
}

fn front_matter_name(text: &str) -> Option<String> {
    let mut lines = text.lines();
    lines.next().filter(|line| line.trim_end() == "---")?;
    let mut header = Vec::new();
    loop {
        match lines.next()? {
            line if line.trim_end() == "---" => break,
            line => header.push(line),
        }
    }
    let name = header
        .into_iter()
        .find_map(|line| line.strip_prefix("name:"))?
        .trim()
        .trim_matches(['"', '\'']);
    (!name.is_empty()).then(|| name.to_owned())
}

/// The `[[name]]` links of a line of prose, without their alias or section.
fn wiki(prose: &str, cited: &mut Citations) {
    for after in prose.split("[[").skip(1) {
        let Some((inside, _)) = after.split_once("]]") else {
            continue;
        };
        let name = inside.split(['|', '#']).next().unwrap_or_default().trim();
        if !name.is_empty() {
            cited.add(Some((LinkKind::Link, Cited::Wiki(name.to_owned()))));
        }
    }
}

/// Markdown links, cited paths and names, and pull request or issue mentions.
/// Fenced code blocks are examples, not citations.
pub(super) fn references(source: &str, text: &str, limit: usize) -> Citations {
    citations(source, text, limit, Content::Workspace)
}

/// [`references`], with the `[[name]]` links when the text is a memory page.
fn citations(source: &str, text: &str, limit: usize, kind: Content) -> Citations {
    let mut cited = Citations {
        limit,
        ..Citations::default()
    };
    let mut inside = Vec::new();
    let mut open: Option<Fence> = None;
    for line in text.lines() {
        let spaced = without_tabs(line);
        let (held, content) = within(&spaced, &inside);
        // A block ends with the container that holds it.
        if let Some(opening) = open.take_if(|_| held == inside.len()) {
            let closed = fence(content).is_some_and(|fence| fence.closes(&opening));
            open = (!closed).then_some(opening);
            continue;
        }
        inside.truncate(held);
        open = fence(containers(content, &mut inside));
        if open.is_some() {
            continue;
        }
        let prose = without_code(line, |span| cited.add(code_span(span)));
        if kind == Content::Memory {
            wiki(&prose, &mut cited);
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

/// The line with a space in place of each code span, which goes to `code`. A
/// span closes at the next run of as many backticks; a run without one is text.
fn without_code(line: &str, mut code: impl FnMut(&str)) -> String {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for (at, _) in line.match_indices('`') {
        match runs.last_mut() {
            Some(run) if run.end == at => run.end += 1,
            _ => runs.push(at..at + 1),
        }
    }
    // Where each length comes last, so that no run looks for a closing in vain.
    let last: HashMap<usize, usize> = runs.iter().map(|run| (run.len(), run.start)).collect();
    let mut prose = String::new();
    let mut done = 0;
    let mut runs = runs.into_iter();
    while let Some(opening) = runs.next() {
        if last[&opening.len()] == opening.start {
            continue;
        }
        if let Some(closing) = runs.find(|run| run.len() == opening.len()) {
            prose.push_str(&line[done..opening.start]);
            prose.push(' ');
            code(&line[opening.end..closing.start]);
            done = closing.end;
        }
    }
    prose.push_str(&line[done..]);
    prose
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
    let path = target
        .split(['#', '?'])
        .next()?
        .replace("%20", " ")
        .replace('\\', "/");
    if path.is_empty() || path.contains(':') || is_rooted(&path) {
        return None;
    }
    let base = source.rsplit_once('/').map_or("", |(folder, _)| folder);
    Some((LinkKind::Link, Cited::File(resolve(base, &path)?)))
}

/// Starts at a file system root, a drive or the user's home, not in the
/// workspace. Takes `/` separators only.
fn is_rooted(path: &str) -> bool {
    let drive = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    drive || path.starts_with('/') || path == "~" || path.starts_with("~/")
}

fn code_span(span: &str) -> Option<(LinkKind, Cited)> {
    if span.is_empty() || span.contains(char::is_whitespace) || span.contains("://") {
        return None;
    }
    if let Some(id) = github(span) {
        return Some((LinkKind::Github, Cited::Github(id)));
    }
    if span.contains(['/', '\\']) {
        let path = span.replace('\\', "/");
        if is_rooted(&path) {
            return None;
        }
        return Some((LinkKind::Path, Cited::File(resolve("", &path)?)));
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
