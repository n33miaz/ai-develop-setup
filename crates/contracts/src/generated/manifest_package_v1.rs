// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/manifest.package.v1.schema.json. Não edite à mão.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::support;
use crate::support::{ContractError, Pattern};

/// Manifesto do pacote. O que acompanha o zip do pacote de instalação: a versão, o nome, o tamanho e o SHA-256 do zip e, para cada arquivo dentro dele, caminho, tamanho e SHA-256 (hexadecimal minúsculo, sem prefixo). O instalador confere o zip e cada arquivo contra este manifesto antes de descompactar; sem SHA-256 não há conferência, então nenhum dos dois pode faltar. A assinatura fica em arquivo à parte, sobre os bytes exatos deste JSON.
///
/// `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestPackageV1 {
    pub schema: ManifestPackageV1Schema,
    pub version: ManifestPackageV1Version,
    pub archive: ManifestPackageV1Archive,
    pub files: ManifestPackageV1Files,
}

/// `schema` in `urn:ads:manifest:package:1`.
///
/// Always `"urn:ads:manifest:package:1"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ManifestPackageV1Schema;

impl ManifestPackageV1Schema {
    pub const VALUE: &str = "urn:ads:manifest:package:1";
}

impl Serialize for ManifestPackageV1Schema {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for ManifestPackageV1Schema {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

static MANIFEST_PACKAGE_V1_VERSION_PATTERN: Pattern = Pattern::new(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$",
);

/// `version` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestPackageV1Version(String);

impl ManifestPackageV1Version {
    pub const MAX_CHARS: usize = 128;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("ManifestPackageV1Version", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS && MANIFEST_PACKAGE_V1_VERSION_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestPackageV1Version {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestPackageV1Version> for String {
    fn from(value: ManifestPackageV1Version) -> String {
        value.0
    }
}

impl fmt::Display for ManifestPackageV1Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestPackageV1Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `archive` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestPackageV1Archive {
    pub name: ManifestPackageV1ArchiveName,
    pub size: ManifestPackageV1ArchiveSize,
    pub sha256: ManifestPackageV1Sha256,
}

static MANIFEST_PACKAGE_V1_ARCHIVE_NAME_PATTERN: Pattern = Pattern::new(
    r"^ads-(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?\.zip$",
);

/// `archive.name` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestPackageV1ArchiveName(String);

impl ManifestPackageV1ArchiveName {
    pub const MAX_CHARS: usize = 160;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("ManifestPackageV1ArchiveName", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length <= Self::MAX_CHARS && MANIFEST_PACKAGE_V1_ARCHIVE_NAME_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestPackageV1ArchiveName {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestPackageV1ArchiveName> for String {
    fn from(value: ManifestPackageV1ArchiveName) -> String {
        value.0
    }
}

impl fmt::Display for ManifestPackageV1ArchiveName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestPackageV1ArchiveName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `archive.size` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u64")]
pub struct ManifestPackageV1ArchiveSize(u64);

impl ManifestPackageV1ArchiveSize {
    pub fn new(value: u64) -> Result<Self, ContractError> {
        if (0..=9007199254740991).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "ManifestPackageV1ArchiveSize",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for ManifestPackageV1ArchiveSize {
    type Error = ContractError;

    fn try_from(value: u64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<ManifestPackageV1ArchiveSize> for u64 {
    fn from(value: ManifestPackageV1ArchiveSize) -> u64 {
        value.0
    }
}

impl Serialize for ManifestPackageV1ArchiveSize {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

static MANIFEST_PACKAGE_V1_SHA256_PATTERN: Pattern = Pattern::new(r"^[0-9a-f]{64}$");

/// SHA-256 em 64 hexadecimais minúsculos, sem prefixo (formato que o gerador do pacote grava).
///
/// `$defs.sha256` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestPackageV1Sha256(String);

impl ManifestPackageV1Sha256 {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("ManifestPackageV1Sha256", text))
        }
    }

    fn accepts(text: &str) -> bool {
        MANIFEST_PACKAGE_V1_SHA256_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestPackageV1Sha256 {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestPackageV1Sha256> for String {
    fn from(value: ManifestPackageV1Sha256) -> String {
        value.0
    }
}

impl fmt::Display for ManifestPackageV1Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestPackageV1Sha256 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `files` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<ManifestPackageV1FilesItem>")]
pub struct ManifestPackageV1Files(Vec<ManifestPackageV1FilesItem>);

impl ManifestPackageV1Files {
    pub fn new(items: Vec<ManifestPackageV1FilesItem>) -> Result<Self, ContractError> {
        if !items.is_empty() {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "ManifestPackageV1Files",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[ManifestPackageV1FilesItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<ManifestPackageV1FilesItem> {
        self.0
    }
}

impl TryFrom<Vec<ManifestPackageV1FilesItem>> for ManifestPackageV1Files {
    type Error = ContractError;

    fn try_from(items: Vec<ManifestPackageV1FilesItem>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<ManifestPackageV1Files> for Vec<ManifestPackageV1FilesItem> {
    fn from(value: ManifestPackageV1Files) -> Vec<ManifestPackageV1FilesItem> {
        value.0
    }
}

impl Serialize for ManifestPackageV1Files {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `files[]` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestPackageV1FilesItem {
    pub path: ManifestPackageV1EntryPath,
    pub size: ManifestPackageV1FilesItemSize,
    pub sha256: ManifestPackageV1Sha256,
}

static MANIFEST_PACKAGE_V1_ENTRY_PATH_PATTERN: Pattern = Pattern::new(
    r#"^[^/\\:"<>|?*\x{0000}-\x{001f}\x{007f}]+(/[^/\\:"<>|?*\x{0000}-\x{001f}\x{007f}]+)*$"#,
);
static MANIFEST_PACKAGE_V1_ENTRY_PATH_EXCLUDED_1: Pattern = Pattern::new(r"[^\x{0020}-\x{007e}]");
static MANIFEST_PACKAGE_V1_ENTRY_PATH_EXCLUDED_2: Pattern = Pattern::new(r"(^|/)\.{1,2}(/|$)");
static MANIFEST_PACKAGE_V1_ENTRY_PATH_EXCLUDED_3: Pattern = Pattern::new(r"[. ](/|$)");
static MANIFEST_PACKAGE_V1_ENTRY_PATH_EXCLUDED_4: Pattern = Pattern::new(
    r"(^|/)([Cc][Oo][Nn](([Ii][Nn]|[Oo][Uu][Tt])\$)?|[Pp][Rr][Nn]|[Aa][Uu][Xx]|[Nn][Uu][Ll]|([Cc][Oo][Mm]|[Ll][Pp][Tt])[0-9]) *(\.[^/]*)?(/|$)",
);

/// Caminho relativo dentro do zip, em ASCII imprimível com barra normal; sem raiz, barra invertida, caracteres de controle ou inválidos no Windows (: < > " | ? *), segmento vazio, '.' ou '..', segmento terminado em '.' ou espaço, nem nome de dispositivo do Windows.
///
/// `$defs.entry_path` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct ManifestPackageV1EntryPath(String);

impl ManifestPackageV1EntryPath {
    pub const MAX_CHARS: usize = 260;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new("ManifestPackageV1EntryPath", text))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length)
            && MANIFEST_PACKAGE_V1_ENTRY_PATH_PATTERN.matches(text)
            && !MANIFEST_PACKAGE_V1_ENTRY_PATH_EXCLUDED_1.matches(text)
            && !MANIFEST_PACKAGE_V1_ENTRY_PATH_EXCLUDED_2.matches(text)
            && !MANIFEST_PACKAGE_V1_ENTRY_PATH_EXCLUDED_3.matches(text)
            && !MANIFEST_PACKAGE_V1_ENTRY_PATH_EXCLUDED_4.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ManifestPackageV1EntryPath {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<ManifestPackageV1EntryPath> for String {
    fn from(value: ManifestPackageV1EntryPath) -> String {
        value.0
    }
}

impl fmt::Display for ManifestPackageV1EntryPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for ManifestPackageV1EntryPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `files[].size` in `urn:ads:manifest:package:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u64")]
pub struct ManifestPackageV1FilesItemSize(u64);

impl ManifestPackageV1FilesItemSize {
    pub fn new(value: u64) -> Result<Self, ContractError> {
        if (0..=9007199254740991).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "ManifestPackageV1FilesItemSize",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for ManifestPackageV1FilesItemSize {
    type Error = ContractError;

    fn try_from(value: u64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<ManifestPackageV1FilesItemSize> for u64 {
    fn from(value: ManifestPackageV1FilesItemSize) -> u64 {
        value.0
    }
}

impl Serialize for ManifestPackageV1FilesItemSize {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
