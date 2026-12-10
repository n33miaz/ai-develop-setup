// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/record.organize-portable.v1.schema.json. Não edite à mão.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::support;
use crate::support::{ContractError, Pattern};

/// Organização aprovada sem caminhos da máquina. Os movimentos que o dono aprovou num plano de organização, só pelo nome do arquivo e pela categoria, para levar a outra máquina. Não traz pasta, caminho, identificador de plano nem consentimento: quem importa escolhe a pasta, faz um ensaio novo e consente item a item.
///
/// `urn:ads:record:organize-portable:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordOrganizePortableV1 {
    pub version: RecordOrganizePortableV1Version,
    pub items: RecordOrganizePortableV1Items,
}

/// `version` in `urn:ads:record:organize-portable:1`.
///
/// Always `1`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RecordOrganizePortableV1Version;

impl RecordOrganizePortableV1Version {
    pub const VALUE: i64 = 1;
}

impl Serialize for RecordOrganizePortableV1Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for RecordOrganizePortableV1Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_i64(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `items` in `urn:ads:record:organize-portable:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<RecordOrganizePortableV1ItemsItem>")]
pub struct RecordOrganizePortableV1Items(Vec<RecordOrganizePortableV1ItemsItem>);

impl RecordOrganizePortableV1Items {
    pub const MAX_ITEMS: usize = 10000;

    pub fn new(items: Vec<RecordOrganizePortableV1ItemsItem>) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "RecordOrganizePortableV1Items",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[RecordOrganizePortableV1ItemsItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<RecordOrganizePortableV1ItemsItem> {
        self.0
    }
}

impl TryFrom<Vec<RecordOrganizePortableV1ItemsItem>> for RecordOrganizePortableV1Items {
    type Error = ContractError;

    fn try_from(items: Vec<RecordOrganizePortableV1ItemsItem>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<RecordOrganizePortableV1Items> for Vec<RecordOrganizePortableV1ItemsItem> {
    fn from(value: RecordOrganizePortableV1Items) -> Vec<RecordOrganizePortableV1ItemsItem> {
        value.0
    }
}

impl Serialize for RecordOrganizePortableV1Items {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `items[]` in `urn:ads:record:organize-portable:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordOrganizePortableV1ItemsItem {
    pub source: RecordOrganizePortableV1EntryName,
    pub category: RecordOrganizePortableV1EntryName,
}

static RECORD_ORGANIZE_PORTABLE_V1_ENTRY_NAME_PATTERN: Pattern =
    Pattern::new(r"^[^/\\:\x{0000}-\x{001f}\x{007f}-\x{009f}]+$");
static RECORD_ORGANIZE_PORTABLE_V1_ENTRY_NAME_EXCLUDED_1: Pattern = Pattern::new(r"[. ]$");
static RECORD_ORGANIZE_PORTABLE_V1_ENTRY_NAME_EXCLUDED_2: Pattern = Pattern::new(
    r"^([Cc][Oo][Nn]|[Pp][Rr][Nn]|[Aa][Uu][Xx]|[Nn][Uu][Ll]|([Cc][Oo][Mm]|[Ll][Pp][Tt])[0-9\x{00b9}\x{00b2}\x{00b3}])[ \x{00a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}]*(\.[^/]*)?$",
);
static RECORD_ORGANIZE_PORTABLE_V1_ENTRY_NAME_EXCLUDED_3: Pattern = Pattern::new(r"~[0-9]+(\.|$)");

/// Um nome só, que o Windows lê como está escrito: sem separador de caminho, sem dois-pontos, sem caractere de controle, sem ponto ou espaço no fim (o que exclui '.' e '..'), sem nome de dispositivo (com qualquer extensão) e sem nome curto 8.3.
///
/// `$defs.entry_name` in `urn:ads:record:organize-portable:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct RecordOrganizePortableV1EntryName(String);

impl RecordOrganizePortableV1EntryName {
    pub const MAX_CHARS: usize = 255;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "RecordOrganizePortableV1EntryName",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        (1..=Self::MAX_CHARS).contains(&length)
            && RECORD_ORGANIZE_PORTABLE_V1_ENTRY_NAME_PATTERN.matches(text)
            && !RECORD_ORGANIZE_PORTABLE_V1_ENTRY_NAME_EXCLUDED_1.matches(text)
            && !RECORD_ORGANIZE_PORTABLE_V1_ENTRY_NAME_EXCLUDED_2.matches(text)
            && !RECORD_ORGANIZE_PORTABLE_V1_ENTRY_NAME_EXCLUDED_3.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RecordOrganizePortableV1EntryName {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<RecordOrganizePortableV1EntryName> for String {
    fn from(value: RecordOrganizePortableV1EntryName) -> String {
        value.0
    }
}

impl fmt::Display for RecordOrganizePortableV1EntryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RecordOrganizePortableV1EntryName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
