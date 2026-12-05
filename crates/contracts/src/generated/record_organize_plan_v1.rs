// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/record.organize-plan.v1.schema.json. Não edite à mão.

use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_abspath_v2::CommonAbspathV2;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use crate::support;
use crate::support::{ContractError, JsonType, Literal, Pattern, Rule};

static RECORD_ORGANIZE_PLAN_V1_RULES: &[(&str, Rule)] = &[(
    "#/if",
    Rule::If {
        when: &Rule::Properties(&[("dry_run", Rule::Const(Literal::Bool(true)))]),
        then: Some(&Rule::Properties(&[(
            "moves",
            Rule::AllOf(&[
                Rule::Type(&[JsonType::Array]),
                Rule::Items(&Rule::AllOf(&[
                    Rule::Type(&[JsonType::Object]),
                    Rule::Properties(&[("consent", Rule::Const(Literal::Bool(false)))]),
                ])),
            ]),
        )])),
        otherwise: None,
    },
)];

/// Plano de organização de uma pasta. Proposta de mover os arquivos de uma pasta escolhida para subpastas por categoria. Cada movimento traz a origem, o destino, o local da cópia de segurança e o consentimento daquele item. Todos os caminhos são relativos à pasta escolhida (root); nenhum sai dela. Com dry_run verdadeiro nenhum item pode estar consentido, e só um plano com dry_run falso e itens consentidos é executável. Os itens recusados no planejamento ficam em skipped, com o motivo.
///
/// `urn:ads:record:organize-plan:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "RecordOrganizePlanV1Fields")]
pub struct RecordOrganizePlanV1(RecordOrganizePlanV1Fields);

/// The fields of [`RecordOrganizePlanV1`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordOrganizePlanV1Fields {
    pub version: RecordOrganizePlanV1Version,
    pub plan_id: CommonUlidV1,
    pub created_at: CommonTimestampV1,
    pub root: CommonAbspathV2,
    pub dry_run: bool,
    pub moves: RecordOrganizePlanV1Moves,
    pub skipped: RecordOrganizePlanV1Skipped,
}

impl RecordOrganizePlanV1 {
    pub fn new(fields: RecordOrganizePlanV1Fields) -> Result<Self, ContractError> {
        support::check_rules(
            "RecordOrganizePlanV1",
            &fields,
            RECORD_ORGANIZE_PLAN_V1_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> RecordOrganizePlanV1Fields {
        self.0
    }
}

impl Deref for RecordOrganizePlanV1 {
    type Target = RecordOrganizePlanV1Fields;

    fn deref(&self) -> &RecordOrganizePlanV1Fields {
        &self.0
    }
}

impl TryFrom<RecordOrganizePlanV1Fields> for RecordOrganizePlanV1 {
    type Error = ContractError;

    fn try_from(fields: RecordOrganizePlanV1Fields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<RecordOrganizePlanV1> for RecordOrganizePlanV1Fields {
    fn from(value: RecordOrganizePlanV1) -> RecordOrganizePlanV1Fields {
        value.0
    }
}

impl Serialize for RecordOrganizePlanV1 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `version` in `urn:ads:record:organize-plan:1`.
///
/// Always `1`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RecordOrganizePlanV1Version;

impl RecordOrganizePlanV1Version {
    pub const VALUE: i64 = 1;
}

impl Serialize for RecordOrganizePlanV1Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for RecordOrganizePlanV1Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_i64(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `moves` in `urn:ads:record:organize-plan:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<RecordOrganizePlanV1MovesItem>")]
pub struct RecordOrganizePlanV1Moves(Vec<RecordOrganizePlanV1MovesItem>);

impl RecordOrganizePlanV1Moves {
    pub const MAX_ITEMS: usize = 10000;

    pub fn new(items: Vec<RecordOrganizePlanV1MovesItem>) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "RecordOrganizePlanV1Moves",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[RecordOrganizePlanV1MovesItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<RecordOrganizePlanV1MovesItem> {
        self.0
    }
}

impl TryFrom<Vec<RecordOrganizePlanV1MovesItem>> for RecordOrganizePlanV1Moves {
    type Error = ContractError;

    fn try_from(items: Vec<RecordOrganizePlanV1MovesItem>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<RecordOrganizePlanV1Moves> for Vec<RecordOrganizePlanV1MovesItem> {
    fn from(value: RecordOrganizePlanV1Moves) -> Vec<RecordOrganizePlanV1MovesItem> {
        value.0
    }
}

impl Serialize for RecordOrganizePlanV1Moves {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `moves[]` in `urn:ads:record:organize-plan:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordOrganizePlanV1MovesItem {
    pub source: RecordOrganizePlanV1EntryName,
    pub destination: RecordOrganizePlanV1EntryPath,
    pub backup: RecordOrganizePlanV1EntryPath,
    pub category: RecordOrganizePlanV1EntryName,
    pub consent: bool,
}

static RECORD_ORGANIZE_PLAN_V1_ENTRY_NAME_PATTERN: Pattern =
    Pattern::new(r"^[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+$");
static RECORD_ORGANIZE_PLAN_V1_ENTRY_NAME_EXCLUDED_1: Pattern = Pattern::new(r"[. ]$");
static RECORD_ORGANIZE_PLAN_V1_ENTRY_NAME_EXCLUDED_2: Pattern = Pattern::new(
    r"^([Cc][Oo][Nn]|[Pp][Rr][Nn]|[Aa][Uu][Xx]|[Nn][Uu][Ll]|([Cc][Oo][Mm]|[Ll][Pp][Tt])[0-9\x{00b9}\x{00b2}\x{00b3}])[ \x{00a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}]*(\.[^/]*)?$",
);
static RECORD_ORGANIZE_PLAN_V1_ENTRY_NAME_EXCLUDED_3: Pattern = Pattern::new(r"~[0-9]+(\.|$)");

/// Um nome só, que o Windows lê como está escrito: sem separador de caminho, sem dois-pontos, sem caractere de controle, sem ponto ou espaço no fim (o que exclui '.' e '..'), sem nome de dispositivo (com qualquer extensão) e sem nome curto 8.3.
///
/// `$defs.entry_name` in `urn:ads:record:organize-plan:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct RecordOrganizePlanV1EntryName(String);

impl RecordOrganizePlanV1EntryName {
    pub const MAX_CHARS: usize = 255;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("RecordOrganizePlanV1EntryName", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length)
            && RECORD_ORGANIZE_PLAN_V1_ENTRY_NAME_PATTERN.matches(text)
            && !RECORD_ORGANIZE_PLAN_V1_ENTRY_NAME_EXCLUDED_1.matches(text)
            && !RECORD_ORGANIZE_PLAN_V1_ENTRY_NAME_EXCLUDED_2.matches(text)
            && !RECORD_ORGANIZE_PLAN_V1_ENTRY_NAME_EXCLUDED_3.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RecordOrganizePlanV1EntryName {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<RecordOrganizePlanV1EntryName> for String {
    fn from(value: RecordOrganizePlanV1EntryName) -> String {
        value.0
    }
}

impl fmt::Display for RecordOrganizePlanV1EntryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RecordOrganizePlanV1EntryName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static RECORD_ORGANIZE_PLAN_V1_ENTRY_PATH_PATTERN: Pattern = Pattern::new(
    r"^[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+(/[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+)*$",
);
static RECORD_ORGANIZE_PLAN_V1_ENTRY_PATH_EXCLUDED_1: Pattern = Pattern::new(r"[. ](/|$)");
static RECORD_ORGANIZE_PLAN_V1_ENTRY_PATH_EXCLUDED_2: Pattern = Pattern::new(
    r"(^|/)([Cc][Oo][Nn]|[Pp][Rr][Nn]|[Aa][Uu][Xx]|[Nn][Uu][Ll]|([Cc][Oo][Mm]|[Ll][Pp][Tt])[0-9\x{00b9}\x{00b2}\x{00b3}])[ \x{00a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}]*(\.[^/]*)?(/|$)",
);
static RECORD_ORGANIZE_PLAN_V1_ENTRY_PATH_EXCLUDED_3: Pattern = Pattern::new(r"~[0-9]+(\.|/|$)");

/// Caminho relativo à pasta escolhida, com barra normal, sem raiz, sem segmento vazio, em que cada segmento obedece às regras de um nome só (entry_name).
///
/// `$defs.entry_path` in `urn:ads:record:organize-plan:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct RecordOrganizePlanV1EntryPath(String);

impl RecordOrganizePlanV1EntryPath {
    pub const MAX_CHARS: usize = 1024;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("RecordOrganizePlanV1EntryPath", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length)
            && RECORD_ORGANIZE_PLAN_V1_ENTRY_PATH_PATTERN.matches(text)
            && !RECORD_ORGANIZE_PLAN_V1_ENTRY_PATH_EXCLUDED_1.matches(text)
            && !RECORD_ORGANIZE_PLAN_V1_ENTRY_PATH_EXCLUDED_2.matches(text)
            && !RECORD_ORGANIZE_PLAN_V1_ENTRY_PATH_EXCLUDED_3.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RecordOrganizePlanV1EntryPath {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<RecordOrganizePlanV1EntryPath> for String {
    fn from(value: RecordOrganizePlanV1EntryPath) -> String {
        value.0
    }
}

impl fmt::Display for RecordOrganizePlanV1EntryPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RecordOrganizePlanV1EntryPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `skipped` in `urn:ads:record:organize-plan:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<RecordOrganizePlanV1SkippedItem>")]
pub struct RecordOrganizePlanV1Skipped(Vec<RecordOrganizePlanV1SkippedItem>);

impl RecordOrganizePlanV1Skipped {
    pub const MAX_ITEMS: usize = 10000;

    pub fn new(items: Vec<RecordOrganizePlanV1SkippedItem>) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "RecordOrganizePlanV1Skipped",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[RecordOrganizePlanV1SkippedItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<RecordOrganizePlanV1SkippedItem> {
        self.0
    }
}

impl TryFrom<Vec<RecordOrganizePlanV1SkippedItem>> for RecordOrganizePlanV1Skipped {
    type Error = ContractError;

    fn try_from(items: Vec<RecordOrganizePlanV1SkippedItem>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<RecordOrganizePlanV1Skipped> for Vec<RecordOrganizePlanV1SkippedItem> {
    fn from(value: RecordOrganizePlanV1Skipped) -> Vec<RecordOrganizePlanV1SkippedItem> {
        value.0
    }
}

impl Serialize for RecordOrganizePlanV1Skipped {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `skipped[]` in `urn:ads:record:organize-plan:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordOrganizePlanV1SkippedItem {
    pub name: RecordOrganizePlanV1ListedName,
    pub reason: RecordOrganizePlanV1SkippedItemReason,
}

static RECORD_ORGANIZE_PLAN_V1_LISTED_NAME_PATTERN: Pattern =
    Pattern::new(r"^[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+$");
static RECORD_ORGANIZE_PLAN_V1_LISTED_NAME_EXCLUDED: Pattern = Pattern::new(r"^\.\.?$");

/// Nome de um item listado e recusado, que nunca vira caminho: sem separador, sem dois-pontos, sem caractere de controle, e diferente de '.' e '..'.
///
/// `$defs.listed_name` in `urn:ads:record:organize-plan:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct RecordOrganizePlanV1ListedName(String);

impl RecordOrganizePlanV1ListedName {
    pub const MAX_CHARS: usize = 255;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("RecordOrganizePlanV1ListedName", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length)
            && RECORD_ORGANIZE_PLAN_V1_LISTED_NAME_PATTERN.matches(text)
            && !RECORD_ORGANIZE_PLAN_V1_LISTED_NAME_EXCLUDED.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RecordOrganizePlanV1ListedName {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<RecordOrganizePlanV1ListedName> for String {
    fn from(value: RecordOrganizePlanV1ListedName) -> String {
        value.0
    }
}

impl fmt::Display for RecordOrganizePlanV1ListedName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RecordOrganizePlanV1ListedName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `skipped[].reason` in `urn:ads:record:organize-plan:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecordOrganizePlanV1SkippedItemReason {
    #[serde(rename = "directory")]
    Directory,
    #[serde(rename = "symlink")]
    Symlink,
    #[serde(rename = "special")]
    Special,
    #[serde(rename = "hidden")]
    Hidden,
    #[serde(rename = "unsafe_name")]
    UnsafeName,
    #[serde(rename = "name_conflict")]
    NameConflict,
}

impl RecordOrganizePlanV1SkippedItemReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Directory => "directory",
            Self::Symlink => "symlink",
            Self::Special => "special",
            Self::Hidden => "hidden",
            Self::UnsafeName => "unsafe_name",
            Self::NameConflict => "name_conflict",
        }
    }
}
