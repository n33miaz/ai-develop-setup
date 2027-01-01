//! Bounded graph of workspace files, memory pages and tasks, built from entries
//! the caller supplies. Nothing is read from disk.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Deserializer, de};

use crate::gate::{is_short_name, same_name_loosely};

pub mod links;
pub mod scan;

pub const DEFAULT_POLICY: &str = include_str!("../../../defaults/graph.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    #[serde(deserialize_with = "bounded::<_, 1, 20_000>")]
    max_nodes: usize,
    #[serde(deserialize_with = "bounded::<_, 0, 100_000>")]
    max_edges: usize,
    #[serde(deserialize_with = "bounded::<_, 0, 1_000>")]
    max_references_per_entry: usize,
    #[serde(deserialize_with = "bounded::<_, 16, 4_096>")]
    max_id_bytes: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    opaque_folders: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    limits: Limits,
    scope: Scope,
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "RawPolicy")]
pub struct GraphPolicy {
    limits: Limits,
    scope: Scope,
}

impl TryFrom<RawPolicy> for GraphPolicy {
    type Error = &'static str;

    fn try_from(RawPolicy { limits, mut scope }: RawPolicy) -> Result<Self, Self::Error> {
        for folder in &mut scope.opaque_folders {
            *folder = relative_path(folder, limits.max_id_bytes)
                .ok_or("scope.opaque_folders entries must be relative folder paths")?;
        }
        Ok(Self { limits, scope })
    }
}

fn bounded<'de, D: Deserializer<'de>, const MIN: usize, const MAX: usize>(
    deserializer: D,
) -> Result<usize, D::Error> {
    let value = usize::deserialize(deserializer)?;
    if (MIN..=MAX).contains(&value) {
        Ok(value)
    } else {
        Err(de::Error::custom(format!(
            "value must be between {MIN} and {MAX}"
        )))
    }
}

impl GraphPolicy {
    pub fn from_toml(input: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(input)
    }

    /// The only way in for a workspace path, whatever source or target carries
    /// it. `None` when the path is invalid.
    fn scoped_path(&self, text: &str) -> Option<ScopedPath> {
        let path = relative_path(text, self.limits.max_id_bytes)?;
        let outermost = self
            .scope
            .opaque_folders
            .iter()
            .enumerate()
            .filter_map(|(rule, folder)| Some((leading_folder(&path, folder)?, rule)))
            .min_by_key(|(folder, _)| folder.len())
            .map(|(folder, rule)| (folder.to_owned(), rule));
        Some(match outermost {
            Some((folder, rule)) => ScopedPath::Opaque { folder, rule },
            None => ScopedPath::Visible(path),
        })
    }
}

enum ScopedPath {
    Visible(String),
    /// Only the opaque folder, as spelled in the path, and the position of the
    /// `scope.opaque_folders` entry it matched; the path below it is dropped.
    Opaque {
        folder: String,
        rule: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    File,
    Report,
    Decision,
}

#[derive(Clone, Copy, Debug)]
pub enum Source<'a> {
    /// A workspace file, by path relative to the workspace.
    File { path: &'a str, kind: FileKind },
    /// A workspace folder, needed only when no file entry is below it. It has
    /// no date or size, and one already in the graph is not a duplicate: its
    /// references count towards the limit of the same folder.
    Folder { path: &'a str },
    /// A memory page, by its path inside the memory store.
    Memory { path: &'a str },
    /// A task, with the workspace file that records it when there is one. The
    /// task is left out when that path is invalid or in an opaque folder.
    Task { id: &'a str, path: Option<&'a str> },
}

#[derive(Clone, Copy, Debug)]
pub enum Target<'a> {
    File(&'a str),
    /// A bare file name; it resolves only when exactly one file carries it.
    FileName(&'a str),
    Memory(&'a str),
    Task(&'a str),
    /// A pull request or issue written as `owner/repository#number`.
    Github(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkKind {
    Link,
    Path,
    Name,
    Mentions,
    Github,
    Task,
}

#[derive(Clone, Copy, Debug)]
pub struct Reference<'a> {
    pub kind: LinkKind,
    pub target: Target<'a>,
}

#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub source: Source<'a>,
    /// Seconds since the Unix epoch.
    pub date: Option<i64>,
    pub size: Option<u64>,
    pub references: &'a [Reference<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Folder,
    Report,
    Decision,
    Memory,
    Task,
    Github,
    /// A folder outside the scope: no children, date or size.
    Opaque,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub kind: NodeKind,
    /// Path, task identifier or `owner/repository#number`; unique per kind family.
    pub id: String,
    pub source_path: Option<String>,
    pub date: Option<i64>,
    pub size: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EdgeKind {
    Contains,
    Reference(LinkKind),
}

/// `from` and `to` index into [`Graph::nodes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
}

/// What was left out, so a caller can tell a partial graph from a whole one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Omitted {
    pub invalid_entries: usize,
    pub duplicate_entries: usize,
    pub hidden_entries: usize,
    pub entries_over_node_limit: usize,
    pub references_over_entry_limit: usize,
    pub unresolved_references: usize,
    pub references_over_node_limit: usize,
    pub edges_over_limit: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub omitted: Omitted,
}

/// Converts a graph to the v1 record contract with stable node and edge order.
/// Node indices in edges are remapped to the sorted node list.
pub fn to_record_graph_v1(
    graph: &Graph,
) -> Result<
    ads_contracts::generated::record_graph_v1::RecordGraphV1,
    ads_contracts::support::ContractError,
> {
    use ads_contracts::generated::record_graph_v1 as contract;

    let mut order: Vec<usize> = (0..graph.nodes.len()).collect();
    order.sort_by(|&left, &right| {
        let left = &graph.nodes[left];
        let right = &graph.nodes[right];
        (record_node_rank(left.kind), left.id.as_str())
            .cmp(&(record_node_rank(right.kind), right.id.as_str()))
    });
    let mut remap = vec![0usize; graph.nodes.len()];
    let nodes = order
        .iter()
        .enumerate()
        .map(|(new_index, &old_index)| {
            remap[old_index] = new_index;
            let node = &graph.nodes[old_index];
            contract::RecordGraphV1NodesItem::new(contract::RecordGraphV1NodesItemFields {
                kind: match node.kind {
                    NodeKind::File => contract::RecordGraphV1NodesItemKind::File,
                    NodeKind::Folder => contract::RecordGraphV1NodesItemKind::Folder,
                    NodeKind::Report => contract::RecordGraphV1NodesItemKind::Report,
                    NodeKind::Decision => contract::RecordGraphV1NodesItemKind::Decision,
                    NodeKind::Memory => contract::RecordGraphV1NodesItemKind::Memory,
                    NodeKind::Task => contract::RecordGraphV1NodesItemKind::Task,
                    NodeKind::Github => contract::RecordGraphV1NodesItemKind::Github,
                    NodeKind::Opaque => contract::RecordGraphV1NodesItemKind::Opaque,
                },
                id: node.id.clone().try_into()?,
                source_path: node
                    .source_path
                    .clone()
                    .map(TryInto::try_into)
                    .transpose()?,
                date: node.date.map(TryInto::try_into).transpose()?,
                size: node.size.map(TryInto::try_into).transpose()?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut edges: Vec<_> = graph
        .edges
        .iter()
        .map(|edge| (remap[edge.from], remap[edge.to], edge.kind))
        .collect();
    edges.sort_by_key(|&(from, to, kind)| (from, to, record_edge_rank(kind)));
    let edges = edges
        .into_iter()
        .map(|(from, to, kind)| {
            Ok(contract::RecordGraphV1EdgesItem {
                from: u16::try_from(from)
                    .map_err(|_| {
                        ads_contracts::support::ContractError::new(
                            "RecordGraphV1NodeIndex",
                            from.to_string(),
                        )
                    })?
                    .try_into()?,
                to: u16::try_from(to)
                    .map_err(|_| {
                        ads_contracts::support::ContractError::new(
                            "RecordGraphV1NodeIndex",
                            to.to_string(),
                        )
                    })?
                    .try_into()?,
                kind: match kind {
                    EdgeKind::Contains => contract::RecordGraphV1EdgesItemKind::Contains,
                    EdgeKind::Reference(LinkKind::Link) => {
                        contract::RecordGraphV1EdgesItemKind::Link
                    }
                    EdgeKind::Reference(LinkKind::Path) => {
                        contract::RecordGraphV1EdgesItemKind::Path
                    }
                    EdgeKind::Reference(LinkKind::Name) => {
                        contract::RecordGraphV1EdgesItemKind::Name
                    }
                    EdgeKind::Reference(LinkKind::Mentions) => {
                        contract::RecordGraphV1EdgesItemKind::Mentions
                    }
                    EdgeKind::Reference(LinkKind::Github) => {
                        contract::RecordGraphV1EdgesItemKind::Github
                    }
                    EdgeKind::Reference(LinkKind::Task) => {
                        contract::RecordGraphV1EdgesItemKind::Task
                    }
                },
            })
        })
        .collect::<Result<Vec<_>, ads_contracts::support::ContractError>>()?;
    let omitted = graph.omitted;
    Ok(contract::RecordGraphV1 {
        version: contract::RecordGraphV1Version,
        nodes: nodes.try_into()?,
        edges: edges.try_into()?,
        omitted: contract::RecordGraphV1Omitted {
            invalid_entries: record_count(omitted.invalid_entries)?,
            duplicate_entries: record_count(omitted.duplicate_entries)?,
            hidden_entries: record_count(omitted.hidden_entries)?,
            entries_over_node_limit: record_count(omitted.entries_over_node_limit)?,
            references_over_entry_limit: record_count(omitted.references_over_entry_limit)?,
            unresolved_references: record_count(omitted.unresolved_references)?,
            references_over_node_limit: record_count(omitted.references_over_node_limit)?,
            edges_over_limit: record_count(omitted.edges_over_limit)?,
        },
    })
}

fn record_count(
    value: usize,
) -> Result<
    ads_contracts::generated::record_graph_v1::RecordGraphV1Count,
    ads_contracts::support::ContractError,
> {
    u64::try_from(value)
        .map_err(|_| {
            ads_contracts::support::ContractError::new("RecordGraphV1Count", value.to_string())
        })?
        .try_into()
}

fn record_node_rank(kind: NodeKind) -> u8 {
    match kind {
        NodeKind::File => 0,
        NodeKind::Folder => 1,
        NodeKind::Report => 2,
        NodeKind::Decision => 3,
        NodeKind::Memory => 4,
        NodeKind::Task => 5,
        NodeKind::Github => 6,
        NodeKind::Opaque => 7,
    }
}

fn record_edge_rank(kind: EdgeKind) -> u8 {
    match kind {
        EdgeKind::Contains => 0,
        EdgeKind::Reference(LinkKind::Link) => 1,
        EdgeKind::Reference(LinkKind::Path) => 2,
        EdgeKind::Reference(LinkKind::Name) => 3,
        EdgeKind::Reference(LinkKind::Mentions) => 4,
        EdgeKind::Reference(LinkKind::Github) => 5,
        EdgeKind::Reference(LinkKind::Task) => 6,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Space {
    Workspace,
    Memory,
    Task,
    Github,
}

enum Skip {
    Invalid,
    Duplicate,
    Hidden,
    NodeLimit,
}

struct Builder<'p> {
    policy: &'p GraphPolicy,
    graph: Graph,
    index: HashMap<(Space, String), usize>,
    /// Opaque nodes by the `scope.opaque_folders` entry they matched, so every
    /// spelling of a folder leads to the same node.
    opaque: HashMap<usize, usize>,
    /// File name to its node, or `None` when more than one file has it.
    names: HashMap<String, Option<usize>>,
    edges: HashSet<Edge>,
}

/// Builds the graph in the order of `entries`; once a limit is reached, later
/// items are counted in [`Graph::omitted`] instead of being added.
pub fn build(policy: &GraphPolicy, entries: &[Entry<'_>]) -> Graph {
    build_counted(policy, entries.iter().map(|entry| (entry, 0)))
}

/// [`build`] for entries that come with the number of references the caller
/// already left out over `max_references_per_entry`.
fn build_counted<'a>(
    policy: &GraphPolicy,
    entries: impl Iterator<Item = (&'a Entry<'a>, usize)>,
) -> Graph {
    let mut builder = Builder {
        policy,
        graph: Graph::default(),
        index: HashMap::new(),
        opaque: HashMap::new(),
        names: HashMap::new(),
        edges: HashSet::new(),
    };
    // Every node exists before any reference is resolved, so order does not
    // decide whether a link to a later entry works.
    let mut accepted = Vec::new();
    for (entry, over) in entries {
        match builder.add_entry(entry) {
            Ok(node) => accepted.push((node, entry.references, over)),
            Err(Skip::Invalid) => builder.graph.omitted.invalid_entries += 1,
            Err(Skip::Duplicate) => builder.graph.omitted.duplicate_entries += 1,
            Err(Skip::Hidden) => builder.graph.omitted.hidden_entries += 1,
            Err(Skip::NodeLimit) => builder.graph.omitted.entries_over_node_limit += 1,
        }
    }
    let limit = policy.limits.max_references_per_entry;
    // Entries that joined the same folder share its limit.
    let mut left = vec![limit; builder.graph.nodes.len()];
    for (from, references, over) in accepted {
        let taken = references.len().min(left[from]);
        left[from] -= taken;
        builder.graph.omitted.references_over_entry_limit += over + references.len() - taken;
        for reference in &references[..taken] {
            builder.add_reference(from, reference);
        }
    }
    builder.graph
}

impl Builder<'_> {
    fn add_entry(&mut self, entry: &Entry<'_>) -> Result<usize, Skip> {
        let max = self.policy.limits.max_id_bytes;
        let (space, id, kind, source_path) = match entry.source {
            Source::File { path, .. } | Source::Folder { path } => {
                let kind = match entry.source {
                    Source::File { kind, .. } => match kind {
                        FileKind::File => NodeKind::File,
                        FileKind::Report => NodeKind::Report,
                        FileKind::Decision => NodeKind::Decision,
                    },
                    _ => NodeKind::Folder,
                };
                return match self.policy.scoped_path(path).ok_or(Skip::Invalid)? {
                    ScopedPath::Visible(path) => self.add_path(&path, None, kind, entry),
                    ScopedPath::Opaque { folder, rule } => {
                        self.add_path(&folder, Some(rule), NodeKind::Opaque, entry)
                    }
                };
            }
            Source::Memory { path } => {
                let path = relative_path(path, max).ok_or(Skip::Invalid)?;
                (Space::Memory, path.clone(), NodeKind::Memory, Some(path))
            }
            Source::Task { id, path } => {
                let id = identifier(id, max).ok_or(Skip::Invalid)?;
                let path = match path {
                    None => None,
                    Some(path) => match self.policy.scoped_path(path).ok_or(Skip::Invalid)? {
                        ScopedPath::Visible(path) => Some(path),
                        ScopedPath::Opaque { .. } => return Err(Skip::Hidden),
                    },
                };
                (Space::Task, id.to_owned(), NodeKind::Task, path)
            }
        };
        if self.index.contains_key(&(space, id.clone())) {
            return Err(Skip::Duplicate);
        }
        if self.free_nodes() == 0 {
            return Err(Skip::NodeLimit);
        }
        Ok(self.push(
            space,
            Node {
                kind,
                id,
                source_path,
                date: entry.date,
                size: entry.size,
            },
        ))
    }

    /// Adds a file or folder, or the opaque folder that hides it (`hidden_by` is
    /// its rule), with the missing folders above, all of them or none.
    fn add_path(
        &mut self,
        leaf: &str,
        hidden_by: Option<usize>,
        kind: NodeKind,
        entry: &Entry<'_>,
    ) -> Result<usize, Skip> {
        if hidden_by.is_some_and(|rule| self.opaque.contains_key(&rule)) {
            return Err(Skip::Hidden);
        }
        let mut missing = Vec::new();
        for prefix in prefixes(leaf) {
            match self.index.get(&(Space::Workspace, prefix.to_owned())) {
                None => missing.push(prefix),
                Some(&node) if prefix == leaf => {
                    let folder = NodeKind::Folder;
                    return match (kind == folder, self.graph.nodes[node].kind == folder) {
                        (true, true) => Ok(node),
                        (false, false) => Err(Skip::Duplicate),
                        _ => Err(Skip::Invalid),
                    };
                }
                Some(&node) if self.graph.nodes[node].kind != NodeKind::Folder => {
                    return Err(Skip::Invalid);
                }
                Some(_) => {}
            }
        }
        if missing.len() > self.free_nodes() {
            return Err(Skip::NodeLimit);
        }
        for prefix in missing {
            let is_leaf = prefix == leaf;
            let kind = if is_leaf { kind } else { NodeKind::Folder };
            let visible_file = !matches!(kind, NodeKind::Folder | NodeKind::Opaque);
            let node = self.push(
                Space::Workspace,
                Node {
                    kind,
                    id: prefix.to_owned(),
                    source_path: Some(prefix.to_owned()),
                    date: entry.date.filter(|_| visible_file),
                    size: entry.size.filter(|_| visible_file),
                },
            );
            if let Some((parent, _)) = prefix.rsplit_once('/') {
                let from = self.index[&(Space::Workspace, parent.to_owned())];
                self.add_edge(from, node, EdgeKind::Contains);
            }
        }
        let node = self.index[&(Space::Workspace, leaf.to_owned())];
        if let Some(rule) = hidden_by {
            self.opaque.insert(rule, node);
            return Err(Skip::Hidden);
        }
        if kind == NodeKind::Folder {
            return Ok(node);
        }
        let name = leaf.rsplit('/').next().unwrap_or(leaf);
        self.names
            .entry(name.to_owned())
            .and_modify(|known| *known = None)
            .or_insert(Some(node));
        Ok(node)
    }

    fn add_reference(&mut self, from: usize, reference: &Reference<'_>) {
        let max = self.policy.limits.max_id_bytes;
        let to = match reference.target {
            Target::File(path) => self.policy.scoped_path(path).and_then(|path| match path {
                ScopedPath::Visible(path) => self.index.get(&(Space::Workspace, path)).copied(),
                ScopedPath::Opaque { rule, .. } => self.opaque.get(&rule).copied(),
            }),
            Target::FileName(name) => self.names.get(name).copied().flatten(),
            Target::Memory(path) => relative_path(path, max)
                .and_then(|path| self.index.get(&(Space::Memory, path)).copied()),
            Target::Task(id) => identifier(id, max)
                .and_then(|id| self.index.get(&(Space::Task, id.to_owned())).copied()),
            Target::Github(text) => match github_id(text, max) {
                Some(id) => match self.index.get(&(Space::Github, id.clone())) {
                    Some(&node) => Some(node),
                    None => return self.add_github(from, id, reference.kind),
                },
                None => None,
            },
        };
        match to {
            Some(to) => self.add_edge(from, to, EdgeKind::Reference(reference.kind)),
            None => self.graph.omitted.unresolved_references += 1,
        }
    }

    /// A pull request or issue node exists only together with an edge to it.
    fn add_github(&mut self, from: usize, id: String, kind: LinkKind) {
        if self.graph.edges.len() >= self.policy.limits.max_edges {
            self.graph.omitted.edges_over_limit += 1;
        } else if self.free_nodes() == 0 {
            self.graph.omitted.references_over_node_limit += 1;
        } else {
            let to = self.push(
                Space::Github,
                Node {
                    kind: NodeKind::Github,
                    id,
                    source_path: None,
                    date: None,
                    size: None,
                },
            );
            self.add_edge(from, to, EdgeKind::Reference(kind));
        }
    }

    fn free_nodes(&self) -> usize {
        self.policy.limits.max_nodes - self.graph.nodes.len()
    }

    fn push(&mut self, space: Space, node: Node) -> usize {
        let position = self.graph.nodes.len();
        self.index.insert((space, node.id.clone()), position);
        self.graph.nodes.push(node);
        position
    }

    fn add_edge(&mut self, from: usize, to: usize, kind: EdgeKind) {
        let edge = Edge { from, to, kind };
        if from == to || self.edges.contains(&edge) {
            return;
        }
        if self.graph.edges.len() >= self.policy.limits.max_edges {
            self.graph.omitted.edges_over_limit += 1;
            return;
        }
        self.edges.insert(edge);
        self.graph.edges.push(edge);
    }
}

fn identifier(text: &str, max: usize) -> Option<&str> {
    (!text.is_empty() && text.len() <= max && !text.chars().any(char::is_control)).then_some(text)
}

/// Normalizes to `/` separators. Refuses anything that could name the same
/// folder in a second way and slip past the scope: absolute paths, `.`, `..`,
/// colons, trailing dots or spaces and Windows short names (`NAME~1`). Unicode
/// is not normalized: see [`leading_folder`].
fn relative_path(text: &str, max: usize) -> Option<String> {
    let path = identifier(text, max)?.replace('\\', "/");
    let safe = path.split('/').all(|part| {
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part.contains(':')
            && !is_short_name(part)
    });
    safe.then_some(path)
}

/// The start of `path` that names `folder`, part by part under the rule of
/// [`same_name_loosely`]. Text only: a composed and a decomposed accent are two
/// names here, even where the file system treats them as one folder.
fn leading_folder<'p>(path: &'p str, folder: &str) -> Option<&'p str> {
    let start = prefixes(path).nth(folder.matches('/').count())?;
    start
        .split('/')
        .zip(folder.split('/'))
        .all(|(mine, theirs)| same_name_loosely(mine, theirs))
        .then_some(start)
}

/// `a`, `a/b`, `a/b/c` for `a/b/c`.
fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(|(end, _)| &path[..end])
        .chain(std::iter::once(path))
}

fn github_id(text: &str, max: usize) -> Option<String> {
    let (repository, number) = identifier(text, max)?.split_once('#')?;
    let (owner, name) = repository.split_once('/')?;
    let part = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let numbered = !number.is_empty()
        && !number.starts_with('0')
        && number.chars().all(|c| c.is_ascii_digit());
    (part(owner) && part(name) && numbered).then(|| text.to_ascii_lowercase())
}
