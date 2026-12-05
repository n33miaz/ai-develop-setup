// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/manifest.instructions.v1.schema.json. Não edite à mão.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_abspath_v2::CommonAbspathV2;
use crate::support;
use crate::support::{ContractError, Pattern};

/// Manifesto das camadas de instruções. Os parâmetros de defaults/instructions.toml: o texto comum instalado nos arquivos de instrução de cada ferramenta, o teto de tamanho do texto renderizado, os marcadores do bloco gerenciado, a origem da regra de autoria, a lista de pastas restritas e um alvo por ferramenta. Os valores dos marcadores têm tipo fixo: `projects_root` e `quarantine_dir` são caminhos absolutos (`urn:ads:common:abspath:2`); `authorship_rule` e `restricted_notice` vêm de textos de uma linha deste manifesto (`$defs/rule_text`). Só descreve; não carrega credencial, caminho de pessoa nem conteúdo de ferramenta.
///
/// `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInstructionsV1 {
    pub schema: ManifestInstructionsV1Schema,
    pub restricted_paths: ManifestInstructionsV1RestrictedPaths,
    pub restricted_notice: ManifestInstructionsV1RestrictedNotice,
    pub limits: ManifestInstructionsV1Limits,
    pub common: ManifestInstructionsV1Common,
    pub markers: ManifestInstructionsV1Markers,
    pub authorship: ManifestInstructionsV1Authorship,
    pub targets: ManifestInstructionsV1Targets,
}

/// `schema` in `urn:ads:manifest:instructions:1`.
///
/// Always `"urn:ads:manifest:instructions:1"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ManifestInstructionsV1Schema;

impl ManifestInstructionsV1Schema {
    pub const VALUE: &str = "urn:ads:manifest:instructions:1";
}

impl Serialize for ManifestInstructionsV1Schema {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for ManifestInstructionsV1Schema {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `restricted_paths` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommonAbspathV2>")]
pub struct ManifestInstructionsV1RestrictedPaths(Vec<CommonAbspathV2>);

impl ManifestInstructionsV1RestrictedPaths {
    pub const MAX_ITEMS: usize = 64;

    pub fn new(items: Vec<CommonAbspathV2>) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1RestrictedPaths",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommonAbspathV2] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommonAbspathV2> {
        self.0
    }
}

impl TryFrom<Vec<CommonAbspathV2>> for ManifestInstructionsV1RestrictedPaths {
    type Error = ContractError;

    fn try_from(items: Vec<CommonAbspathV2>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<ManifestInstructionsV1RestrictedPaths> for Vec<CommonAbspathV2> {
    fn from(value: ManifestInstructionsV1RestrictedPaths) -> Vec<CommonAbspathV2> {
        value.0
    }
}

impl Serialize for ManifestInstructionsV1RestrictedPaths {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `restricted_notice` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInstructionsV1RestrictedNotice {
    pub text: ManifestInstructionsV1RuleText,
}

static MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_PATTERN: Pattern =
    Pattern::new(r"^[^\x{0000}-\x{001f}]+$");
static MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_EXCLUDED_1: Pattern = Pattern::new(r"<!--|-->");
static MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_EXCLUDED_2: Pattern = Pattern::new(r"\{\{|\}\}");
static MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_EXCLUDED_3: Pattern =
    Pattern::new(r"[\x{0000}-\x{001f}\x{007f}-\x{009f}]");
static MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_EXCLUDED_4: Pattern = Pattern::new(
    r"[\x{00ad}\x{034f}\x{061c}\x{115f}\x{1160}\x{17b4}\x{17b5}\x{180b}-\x{180f}\x{200b}-\x{200f}\x{2028}-\x{202e}\x{2060}-\x{206f}\x{3164}\x{fe00}-\x{fe0f}\x{feff}\x{ffa0}\x{fff0}-\x{fffb}\x{1bca0}-\x{1bca3}\x{1d173}-\x{1d17a}\x{e0000}-\x{e0fff}]",
);

/// `$defs.rule_text` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1RuleText(String);

impl ManifestInstructionsV1RuleText {
    pub const MAX_CHARS: usize = 300;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("ManifestInstructionsV1RuleText", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length)
            && MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_PATTERN.matches(text)
            && !MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_EXCLUDED_1.matches(text)
            && !MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_EXCLUDED_2.matches(text)
            && !MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_EXCLUDED_3.matches(text)
            && !MANIFEST_INSTRUCTIONS_V1_RULE_TEXT_EXCLUDED_4.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1RuleText {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1RuleText> for String {
    fn from(value: ManifestInstructionsV1RuleText) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1RuleText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1RuleText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `limits` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInstructionsV1Limits {
    pub rendered_max_bytes: ManifestInstructionsV1LimitsRenderedMaxBytes,
}

/// `limits.rendered_max_bytes` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct ManifestInstructionsV1LimitsRenderedMaxBytes(u32);

impl ManifestInstructionsV1LimitsRenderedMaxBytes {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (1024..=65536).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1LimitsRenderedMaxBytes",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for ManifestInstructionsV1LimitsRenderedMaxBytes {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<ManifestInstructionsV1LimitsRenderedMaxBytes> for u32 {
    fn from(value: ManifestInstructionsV1LimitsRenderedMaxBytes) -> u32 {
        value.0
    }
}

impl Serialize for ManifestInstructionsV1LimitsRenderedMaxBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `common` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInstructionsV1Common {
    pub source: ManifestInstructionsV1CommonSource,
    pub placeholders: ManifestInstructionsV1CommonPlaceholders,
}

static MANIFEST_INSTRUCTIONS_V1_COMMON_SOURCE_PATTERN: Pattern =
    Pattern::new(r"^([A-Za-z0-9_-]+/)*[A-Za-z0-9_-]+\.md$");

/// `common.source` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1CommonSource(String);

impl ManifestInstructionsV1CommonSource {
    pub const MAX_CHARS: usize = 200;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1CommonSource",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS && MANIFEST_INSTRUCTIONS_V1_COMMON_SOURCE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1CommonSource {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1CommonSource> for String {
    fn from(value: ManifestInstructionsV1CommonSource) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1CommonSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1CommonSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `common.placeholders` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<ManifestInstructionsV1CommonPlaceholdersItem>")]
pub struct ManifestInstructionsV1CommonPlaceholders(
    Vec<ManifestInstructionsV1CommonPlaceholdersItem>,
);

impl ManifestInstructionsV1CommonPlaceholders {
    pub const MAX_ITEMS: usize = 32;

    pub fn new(
        items: Vec<ManifestInstructionsV1CommonPlaceholdersItem>,
    ) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1CommonPlaceholders",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[ManifestInstructionsV1CommonPlaceholdersItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<ManifestInstructionsV1CommonPlaceholdersItem> {
        self.0
    }
}

impl TryFrom<Vec<ManifestInstructionsV1CommonPlaceholdersItem>>
    for ManifestInstructionsV1CommonPlaceholders
{
    type Error = ContractError;

    fn try_from(
        items: Vec<ManifestInstructionsV1CommonPlaceholdersItem>,
    ) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<ManifestInstructionsV1CommonPlaceholders>
    for Vec<ManifestInstructionsV1CommonPlaceholdersItem>
{
    fn from(
        value: ManifestInstructionsV1CommonPlaceholders,
    ) -> Vec<ManifestInstructionsV1CommonPlaceholdersItem> {
        value.0
    }
}

impl Serialize for ManifestInstructionsV1CommonPlaceholders {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

static MANIFEST_INSTRUCTIONS_V1_COMMON_PLACEHOLDERS_ITEM_PATTERN: Pattern =
    Pattern::new(r"^[a-z][a-z0-9_]*$");

/// `common.placeholders[]` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1CommonPlaceholdersItem(String);

impl ManifestInstructionsV1CommonPlaceholdersItem {
    pub const MAX_CHARS: usize = 40;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1CommonPlaceholdersItem",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS
            && MANIFEST_INSTRUCTIONS_V1_COMMON_PLACEHOLDERS_ITEM_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1CommonPlaceholdersItem {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1CommonPlaceholdersItem> for String {
    fn from(value: ManifestInstructionsV1CommonPlaceholdersItem) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1CommonPlaceholdersItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1CommonPlaceholdersItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `markers` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInstructionsV1Markers {
    pub begin: ManifestInstructionsV1MarkersBegin,
    pub end: ManifestInstructionsV1MarkersEnd,
    pub version: ManifestInstructionsV1MarkersVersion,
}

static MANIFEST_INSTRUCTIONS_V1_MARKERS_BEGIN_PATTERN: Pattern =
    Pattern::new(r"^<!-- [ -;=?-z|~]*\{\{version\}\}[ -;=?-z|~]* -->$");

/// `markers.begin` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1MarkersBegin(String);

impl ManifestInstructionsV1MarkersBegin {
    pub const MAX_CHARS: usize = 120;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1MarkersBegin",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS && MANIFEST_INSTRUCTIONS_V1_MARKERS_BEGIN_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1MarkersBegin {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1MarkersBegin> for String {
    fn from(value: ManifestInstructionsV1MarkersBegin) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1MarkersBegin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1MarkersBegin {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static MANIFEST_INSTRUCTIONS_V1_MARKERS_END_PATTERN: Pattern =
    Pattern::new(r"^<!-- [^{} <>\x{0000}-\x{001f}][^{}<>\x{0000}-\x{001f}]* -->$");

/// `markers.end` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1MarkersEnd(String);

impl ManifestInstructionsV1MarkersEnd {
    pub const MAX_CHARS: usize = 120;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("ManifestInstructionsV1MarkersEnd", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS && MANIFEST_INSTRUCTIONS_V1_MARKERS_END_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1MarkersEnd {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1MarkersEnd> for String {
    fn from(value: ManifestInstructionsV1MarkersEnd) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1MarkersEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1MarkersEnd {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `markers.version` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u16")]
pub struct ManifestInstructionsV1MarkersVersion(u16);

impl ManifestInstructionsV1MarkersVersion {
    pub fn new(value: u16) -> Result<Self, ContractError> {
        if (1..=9999).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1MarkersVersion",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for ManifestInstructionsV1MarkersVersion {
    type Error = ContractError;

    fn try_from(value: u16) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<ManifestInstructionsV1MarkersVersion> for u16 {
    fn from(value: ManifestInstructionsV1MarkersVersion) -> u16 {
        value.0
    }
}

impl Serialize for ManifestInstructionsV1MarkersVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `authorship` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInstructionsV1Authorship {
    pub source_file: ManifestInstructionsV1AuthorshipSourceFile,
    pub source_key: ManifestInstructionsV1AuthorshipSourceKey,
    pub rules: ManifestInstructionsV1AuthorshipRules,
}

static MANIFEST_INSTRUCTIONS_V1_AUTHORSHIP_SOURCE_FILE_PATTERN: Pattern =
    Pattern::new(r"^([A-Za-z0-9_-]+/)*[A-Za-z0-9_-]+\.toml$");

/// `authorship.source_file` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1AuthorshipSourceFile(String);

impl ManifestInstructionsV1AuthorshipSourceFile {
    pub const MAX_CHARS: usize = 200;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1AuthorshipSourceFile",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS
            && MANIFEST_INSTRUCTIONS_V1_AUTHORSHIP_SOURCE_FILE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1AuthorshipSourceFile {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1AuthorshipSourceFile> for String {
    fn from(value: ManifestInstructionsV1AuthorshipSourceFile) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1AuthorshipSourceFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1AuthorshipSourceFile {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static MANIFEST_INSTRUCTIONS_V1_AUTHORSHIP_SOURCE_KEY_PATTERN: Pattern =
    Pattern::new(r"^[a-z][a-z0-9_.]*$");

/// `authorship.source_key` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1AuthorshipSourceKey(String);

impl ManifestInstructionsV1AuthorshipSourceKey {
    pub const MAX_CHARS: usize = 80;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1AuthorshipSourceKey",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS
            && MANIFEST_INSTRUCTIONS_V1_AUTHORSHIP_SOURCE_KEY_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1AuthorshipSourceKey {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1AuthorshipSourceKey> for String {
    fn from(value: ManifestInstructionsV1AuthorshipSourceKey) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1AuthorshipSourceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1AuthorshipSourceKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `authorship.rules` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInstructionsV1AuthorshipRules {
    pub agent_author: ManifestInstructionsV1RuleText,
    pub executor: ManifestInstructionsV1RuleText,
    pub none: ManifestInstructionsV1RuleText,
}

/// `targets` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<ManifestInstructionsV1TargetsItem>")]
pub struct ManifestInstructionsV1Targets(Vec<ManifestInstructionsV1TargetsItem>);

impl ManifestInstructionsV1Targets {
    pub const MAX_ITEMS: usize = 3;

    pub fn new(items: Vec<ManifestInstructionsV1TargetsItem>) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1Targets",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[ManifestInstructionsV1TargetsItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<ManifestInstructionsV1TargetsItem> {
        self.0
    }
}

impl TryFrom<Vec<ManifestInstructionsV1TargetsItem>> for ManifestInstructionsV1Targets {
    type Error = ContractError;

    fn try_from(items: Vec<ManifestInstructionsV1TargetsItem>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<ManifestInstructionsV1Targets> for Vec<ManifestInstructionsV1TargetsItem> {
    fn from(value: ManifestInstructionsV1Targets) -> Vec<ManifestInstructionsV1TargetsItem> {
        value.0
    }
}

impl Serialize for ManifestInstructionsV1Targets {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `targets[]` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestInstructionsV1TargetsItem {
    pub id: ManifestInstructionsV1TargetsItemId,
    pub display_name: ManifestInstructionsV1TargetsItemDisplayName,
    pub file_name: ManifestInstructionsV1TargetsItemFileName,
    pub verified: bool,
    pub restricted_notice: bool,
    pub restricted_paths_in_text: bool,
}

/// `targets[].id` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ManifestInstructionsV1TargetsItemId {
    #[serde(rename = "claude")]
    Claude,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "gemini")]
    Gemini,
}

impl ManifestInstructionsV1TargetsItemId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
        }
    }
}

/// `targets[].display_name` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1TargetsItemDisplayName(String);

impl ManifestInstructionsV1TargetsItemDisplayName {
    pub const MAX_CHARS: usize = 60;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1TargetsItemDisplayName",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1TargetsItemDisplayName {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1TargetsItemDisplayName> for String {
    fn from(value: ManifestInstructionsV1TargetsItemDisplayName) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1TargetsItemDisplayName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1TargetsItemDisplayName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static MANIFEST_INSTRUCTIONS_V1_TARGETS_ITEM_FILE_NAME_PATTERN: Pattern =
    Pattern::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*\.md$");
static MANIFEST_INSTRUCTIONS_V1_TARGETS_ITEM_FILE_NAME_EXCLUDED_1: Pattern = Pattern::new(
    r"^([Cc][Oo][Nn]|[Pp][Rr][Nn]|[Aa][Uu][Xx]|[Nn][Uu][Ll]|([Cc][Oo][Mm]|[Ll][Pp][Tt])[0-9\x{00b9}\x{00b2}\x{00b3}])[ \x{00a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}]*(\.[^/]*)?$",
);
static MANIFEST_INSTRUCTIONS_V1_TARGETS_ITEM_FILE_NAME_EXCLUDED_2: Pattern = Pattern::new(r"\.\.");

/// `targets[].file_name` in `urn:ads:manifest:instructions:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestInstructionsV1TargetsItemFileName(String);

impl ManifestInstructionsV1TargetsItemFileName {
    pub const MAX_CHARS: usize = 60;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "ManifestInstructionsV1TargetsItemFileName",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS
            && MANIFEST_INSTRUCTIONS_V1_TARGETS_ITEM_FILE_NAME_PATTERN.matches(text)
            && !MANIFEST_INSTRUCTIONS_V1_TARGETS_ITEM_FILE_NAME_EXCLUDED_1.matches(text)
            && !MANIFEST_INSTRUCTIONS_V1_TARGETS_ITEM_FILE_NAME_EXCLUDED_2.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestInstructionsV1TargetsItemFileName {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestInstructionsV1TargetsItemFileName> for String {
    fn from(value: ManifestInstructionsV1TargetsItemFileName) -> String {
        value.0
    }
}

impl fmt::Display for ManifestInstructionsV1TargetsItemFileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestInstructionsV1TargetsItemFileName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
