// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/record.graph.v1.schema.json. Não edite à mão.

use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::support;
use crate::support::{ContractError, JsonType, Literal, Pattern, Rule};

/// Grafo do espaço de trabalho. Nós e arestas entre arquivos do espaço de trabalho, páginas de memória, tarefas e referências do GitHub, com a contagem do que ficou de fora. Espelha o tipo Graph do núcleo. O id de um nó é único só dentro da sua família de tipos: a do espaço de trabalho (file, folder, report, decision e opaque juntos), a memory, a task e a github; o mesmo id pode aparecer em famílias diferentes. As arestas apontam para os nós pelo índice em nodes. O Schema não confere a unicidade do id na família nem se o índice existe: quem produz garante e quem lê confere.
///
/// `urn:ads:record:graph:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordGraphV1 {
    pub version: RecordGraphV1Version,
    pub nodes: RecordGraphV1Nodes,
    pub edges: RecordGraphV1Edges,
    pub omitted: RecordGraphV1Omitted,
}

/// `version` in `urn:ads:record:graph:1`.
///
/// Always `1`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RecordGraphV1Version;

impl RecordGraphV1Version {
    pub const VALUE: i64 = 1;
}

impl Serialize for RecordGraphV1Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for RecordGraphV1Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_i64(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `nodes` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<RecordGraphV1NodesItem>")]
pub struct RecordGraphV1Nodes(Vec<RecordGraphV1NodesItem>);

impl RecordGraphV1Nodes {
    pub const MAX_ITEMS: usize = 20000;

    pub fn new(items: Vec<RecordGraphV1NodesItem>) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "RecordGraphV1Nodes",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[RecordGraphV1NodesItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<RecordGraphV1NodesItem> {
        self.0
    }
}

impl TryFrom<Vec<RecordGraphV1NodesItem>> for RecordGraphV1Nodes {
    type Error = ContractError;

    fn try_from(items: Vec<RecordGraphV1NodesItem>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<RecordGraphV1Nodes> for Vec<RecordGraphV1NodesItem> {
    fn from(value: RecordGraphV1Nodes) -> Vec<RecordGraphV1NodesItem> {
        value.0
    }
}

impl Serialize for RecordGraphV1Nodes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

static RECORD_GRAPH_V1_NODES_ITEM_RULE_PATTERN_1: Pattern = Pattern::new(
    r"^[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+(/[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+)*$",
);
static RECORD_GRAPH_V1_NODES_ITEM_RULE_PATTERN_2: Pattern = Pattern::new(r"[. ](/|$)");
static RECORD_GRAPH_V1_NODES_ITEM_RULE_PATTERN_3: Pattern =
    Pattern::new(r"^[a-z0-9_.-]+/[a-z0-9_.-]+#[1-9][0-9]*$");
static RECORD_GRAPH_V1_NODES_ITEM_RULE_PATTERN_4: Pattern = Pattern::new(r"(^|/)[.][.]?[/#]");

static RECORD_GRAPH_V1_NODES_ITEM_RULES: &[(&str, Rule)] = &[
    (
        "#/properties/nodes/items/allOf/0",
        Rule::If {
            when: &Rule::AllOf(&[
                Rule::Properties(&[(
                    "kind",
                    Rule::Enum(&[
                        Literal::Str("file"),
                        Literal::Str("folder"),
                        Literal::Str("report"),
                        Literal::Str("decision"),
                        Literal::Str("opaque"),
                        Literal::Str("memory"),
                    ]),
                )]),
                Rule::Required(&["kind"]),
            ]),
            then: Some(&Rule::AllOf(&[
                Rule::Required(&["source_path"]),
                Rule::Properties(&[(
                    "id",
                    Rule::AllOf(&[
                        Rule::Type(&[JsonType::String]),
                        Rule::Pattern(&RECORD_GRAPH_V1_NODES_ITEM_RULE_PATTERN_1),
                        Rule::Not(&Rule::Pattern(&RECORD_GRAPH_V1_NODES_ITEM_RULE_PATTERN_2)),
                    ]),
                )]),
            ])),
            otherwise: None,
        },
    ),
    (
        "#/properties/nodes/items/allOf/1",
        Rule::If {
            when: &Rule::AllOf(&[
                Rule::Properties(&[(
                    "kind",
                    Rule::Enum(&[Literal::Str("folder"), Literal::Str("opaque")]),
                )]),
                Rule::Required(&["kind"]),
            ]),
            then: Some(&Rule::Not(&Rule::AnyOf(&[
                Rule::Required(&["date"]),
                Rule::Required(&["size"]),
            ]))),
            otherwise: None,
        },
    ),
    (
        "#/properties/nodes/items/allOf/2",
        Rule::If {
            when: &Rule::AllOf(&[
                Rule::Properties(&[("kind", Rule::Enum(&[Literal::Str("github")]))]),
                Rule::Required(&["kind"]),
            ]),
            then: Some(&Rule::AllOf(&[
                Rule::Not(&Rule::AnyOf(&[
                    Rule::Required(&["source_path"]),
                    Rule::Required(&["date"]),
                    Rule::Required(&["size"]),
                ])),
                Rule::Properties(&[(
                    "id",
                    Rule::AllOf(&[
                        Rule::Type(&[JsonType::String]),
                        Rule::Pattern(&RECORD_GRAPH_V1_NODES_ITEM_RULE_PATTERN_3),
                        Rule::Not(&Rule::Pattern(&RECORD_GRAPH_V1_NODES_ITEM_RULE_PATTERN_4)),
                    ]),
                )]),
            ])),
            otherwise: None,
        },
    ),
];

/// `nodes[]` in `urn:ads:record:graph:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "RecordGraphV1NodesItemFields")]
pub struct RecordGraphV1NodesItem(RecordGraphV1NodesItemFields);

/// The fields of [`RecordGraphV1NodesItem`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordGraphV1NodesItemFields {
    pub kind: RecordGraphV1NodesItemKind,
    pub id: RecordGraphV1NodeId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub source_path: Option<RecordGraphV1SourcePath>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub date: Option<RecordGraphV1NodesItemDate>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub size: Option<RecordGraphV1NodesItemSize>,
}

impl RecordGraphV1NodesItem {
    pub fn new(fields: RecordGraphV1NodesItemFields) -> Result<Self, ContractError> {
        support::check_rules(
            "RecordGraphV1NodesItem",
            &fields,
            RECORD_GRAPH_V1_NODES_ITEM_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> RecordGraphV1NodesItemFields {
        self.0
    }
}

impl Deref for RecordGraphV1NodesItem {
    type Target = RecordGraphV1NodesItemFields;

    fn deref(&self) -> &RecordGraphV1NodesItemFields {
        &self.0
    }
}

impl TryFrom<RecordGraphV1NodesItemFields> for RecordGraphV1NodesItem {
    type Error = ContractError;

    fn try_from(fields: RecordGraphV1NodesItemFields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<RecordGraphV1NodesItem> for RecordGraphV1NodesItemFields {
    fn from(value: RecordGraphV1NodesItem) -> RecordGraphV1NodesItemFields {
        value.0
    }
}

impl Serialize for RecordGraphV1NodesItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Tipo do nó. opaque é uma pasta fora do escopo: sem filhos, data nem tamanho.
///
/// `nodes[].kind` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecordGraphV1NodesItemKind {
    #[serde(rename = "file")]
    File,
    #[serde(rename = "folder")]
    Folder,
    #[serde(rename = "report")]
    Report,
    #[serde(rename = "decision")]
    Decision,
    #[serde(rename = "memory")]
    Memory,
    #[serde(rename = "task")]
    Task,
    #[serde(rename = "github")]
    Github,
    #[serde(rename = "opaque")]
    Opaque,
}

impl RecordGraphV1NodesItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Report => "report",
            Self::Decision => "decision",
            Self::Memory => "memory",
            Self::Task => "task",
            Self::Github => "github",
            Self::Opaque => "opaque",
        }
    }
}

static RECORD_GRAPH_V1_NODE_ID_PATTERN: Pattern =
    Pattern::new(r"^[^\x{0000}-\x{001f}\x{007f}-\x{009f}]+$");

/// Caminho, identificador de tarefa ou owner/repository#number, sem caractere de controle. Único só dentro da família do tipo do nó.
///
/// `$defs.node_id` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct RecordGraphV1NodeId(String);

impl RecordGraphV1NodeId {
    pub const MAX_CHARS: usize = 4096;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("RecordGraphV1NodeId", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length) && RECORD_GRAPH_V1_NODE_ID_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RecordGraphV1NodeId {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<RecordGraphV1NodeId> for String {
    fn from(value: RecordGraphV1NodeId) -> String {
        value.0
    }
}

impl fmt::Display for RecordGraphV1NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RecordGraphV1NodeId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static RECORD_GRAPH_V1_SOURCE_PATH_PATTERN: Pattern = Pattern::new(
    r"^[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+(/[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+)*$",
);
static RECORD_GRAPH_V1_SOURCE_PATH_EXCLUDED: Pattern = Pattern::new(r"[. ](/|$)");

/// Caminho relativo com barra normal, sem raiz, sem segmento vazio, sem dois-pontos, sem caractere de controle e sem segmento terminado em ponto ou espaço (o que exclui '.' e '..').
///
/// `$defs.source_path` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct RecordGraphV1SourcePath(String);

impl RecordGraphV1SourcePath {
    pub const MAX_CHARS: usize = 4096;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("RecordGraphV1SourcePath", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length)
            && RECORD_GRAPH_V1_SOURCE_PATH_PATTERN.matches(text)
            && !RECORD_GRAPH_V1_SOURCE_PATH_EXCLUDED.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RecordGraphV1SourcePath {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<RecordGraphV1SourcePath> for String {
    fn from(value: RecordGraphV1SourcePath) -> String {
        value.0
    }
}

impl fmt::Display for RecordGraphV1SourcePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RecordGraphV1SourcePath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// Segundos desde a época Unix.
///
/// `nodes[].date` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "i64")]
pub struct RecordGraphV1NodesItemDate(i64);

impl RecordGraphV1NodesItemDate {
    pub fn new(value: i64) -> Result<Self, ContractError> {
        if (-9007199254740991..=9007199254740991).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordGraphV1NodesItemDate",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for RecordGraphV1NodesItemDate {
    type Error = ContractError;

    fn try_from(value: i64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordGraphV1NodesItemDate> for i64 {
    fn from(value: RecordGraphV1NodesItemDate) -> i64 {
        value.0
    }
}

impl Serialize for RecordGraphV1NodesItemDate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `nodes[].size` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u64")]
pub struct RecordGraphV1NodesItemSize(u64);

impl RecordGraphV1NodesItemSize {
    pub fn new(value: u64) -> Result<Self, ContractError> {
        if (0..=9007199254740991).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordGraphV1NodesItemSize",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for RecordGraphV1NodesItemSize {
    type Error = ContractError;

    fn try_from(value: u64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordGraphV1NodesItemSize> for u64 {
    fn from(value: RecordGraphV1NodesItemSize) -> u64 {
        value.0
    }
}

impl Serialize for RecordGraphV1NodesItemSize {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `edges` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<RecordGraphV1EdgesItem>")]
pub struct RecordGraphV1Edges(Vec<RecordGraphV1EdgesItem>);

impl RecordGraphV1Edges {
    pub const MAX_ITEMS: usize = 100000;

    pub fn new(items: Vec<RecordGraphV1EdgesItem>) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "RecordGraphV1Edges",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[RecordGraphV1EdgesItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<RecordGraphV1EdgesItem> {
        self.0
    }
}

impl TryFrom<Vec<RecordGraphV1EdgesItem>> for RecordGraphV1Edges {
    type Error = ContractError;

    fn try_from(items: Vec<RecordGraphV1EdgesItem>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<RecordGraphV1Edges> for Vec<RecordGraphV1EdgesItem> {
    fn from(value: RecordGraphV1Edges) -> Vec<RecordGraphV1EdgesItem> {
        value.0
    }
}

impl Serialize for RecordGraphV1Edges {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `edges[]` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordGraphV1EdgesItem {
    pub from: RecordGraphV1NodeIndex,
    pub to: RecordGraphV1NodeIndex,
    pub kind: RecordGraphV1EdgesItemKind,
}

/// Posição do nó em nodes, a partir de 0.
///
/// `$defs.node_index` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u16")]
pub struct RecordGraphV1NodeIndex(u16);

impl RecordGraphV1NodeIndex {
    pub fn new(value: u16) -> Result<Self, ContractError> {
        if (0..=19999).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordGraphV1NodeIndex",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for RecordGraphV1NodeIndex {
    type Error = ContractError;

    fn try_from(value: u16) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordGraphV1NodeIndex> for u16 {
    fn from(value: RecordGraphV1NodeIndex) -> u16 {
        value.0
    }
}

impl Serialize for RecordGraphV1NodeIndex {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// contains liga uma pasta ao que está nela; os demais são o tipo da referência.
///
/// `edges[].kind` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecordGraphV1EdgesItemKind {
    #[serde(rename = "contains")]
    Contains,
    #[serde(rename = "link")]
    Link,
    #[serde(rename = "path")]
    Path,
    #[serde(rename = "name")]
    Name,
    #[serde(rename = "mentions")]
    Mentions,
    #[serde(rename = "github")]
    Github,
    #[serde(rename = "task")]
    Task,
}

impl RecordGraphV1EdgesItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Contains => "contains",
            Self::Link => "link",
            Self::Path => "path",
            Self::Name => "name",
            Self::Mentions => "mentions",
            Self::Github => "github",
            Self::Task => "task",
        }
    }
}

/// O que ficou de fora, para distinguir um grafo parcial de um completo.
///
/// `omitted` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordGraphV1Omitted {
    pub invalid_entries: RecordGraphV1Count,
    pub duplicate_entries: RecordGraphV1Count,
    pub hidden_entries: RecordGraphV1Count,
    pub entries_over_node_limit: RecordGraphV1Count,
    pub references_over_entry_limit: RecordGraphV1Count,
    pub unresolved_references: RecordGraphV1Count,
    pub references_over_node_limit: RecordGraphV1Count,
    pub edges_over_limit: RecordGraphV1Count,
}

/// `$defs.count` in `urn:ads:record:graph:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u64")]
pub struct RecordGraphV1Count(u64);

impl RecordGraphV1Count {
    pub fn new(value: u64) -> Result<Self, ContractError> {
        if (0..=9007199254740991).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new("RecordGraphV1Count", value.to_string()))
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for RecordGraphV1Count {
    type Error = ContractError;

    fn try_from(value: u64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordGraphV1Count> for u64 {
    fn from(value: RecordGraphV1Count) -> u64 {
        value.0
    }
}

impl Serialize for RecordGraphV1Count {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
