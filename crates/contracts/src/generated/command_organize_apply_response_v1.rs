// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.organize.apply.response.v1.schema.json. Não edite à mão.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_ulid_v1::CommonUlidV1;
use crate::support;
use crate::support::ContractError;

/// Resposta de organize.apply. Resposta JSON-RPC 2.0 aceita de organize.apply: o que foi movido, cada item com a cópia de segurança feita antes e conferido depois. Uma aplicação que parou no meio volta como command.response:2 com error e, em error.data, o mesmo resultado parcial (moved, failed, not_attempted).
///
/// `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOrganizeApplyResponseV1 {
    pub jsonrpc: CommandOrganizeApplyResponseV1Jsonrpc,
    pub id: CommonUlidV1,
    pub result: CommandOrganizeApplyResponseV1Result,
}

/// `jsonrpc` in `urn:ads:command:organize.apply.response:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandOrganizeApplyResponseV1Jsonrpc;

impl CommandOrganizeApplyResponseV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandOrganizeApplyResponseV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandOrganizeApplyResponseV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `result` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOrganizeApplyResponseV1Result {
    pub moved: CommandOrganizeApplyResponseV1ResultMoved,
    #[serde(deserialize_with = "support::nullable")]
    pub failed: Option<CommandOrganizeApplyResponseV1ResultFailed>,
    pub not_attempted: CommandOrganizeApplyResponseV1ResultNotAttempted,
}

/// `result.moved` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommandOrganizeApplyResponseV1ResultMovedItem>")]
pub struct CommandOrganizeApplyResponseV1ResultMoved(
    Vec<CommandOrganizeApplyResponseV1ResultMovedItem>,
);

impl CommandOrganizeApplyResponseV1ResultMoved {
    pub const MAX_ITEMS: usize = 10000;

    pub fn new(
        items: Vec<CommandOrganizeApplyResponseV1ResultMovedItem>,
    ) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyResponseV1ResultMoved",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommandOrganizeApplyResponseV1ResultMovedItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommandOrganizeApplyResponseV1ResultMovedItem> {
        self.0
    }
}

impl TryFrom<Vec<CommandOrganizeApplyResponseV1ResultMovedItem>>
    for CommandOrganizeApplyResponseV1ResultMoved
{
    type Error = ContractError;

    fn try_from(
        items: Vec<CommandOrganizeApplyResponseV1ResultMovedItem>,
    ) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<CommandOrganizeApplyResponseV1ResultMoved>
    for Vec<CommandOrganizeApplyResponseV1ResultMovedItem>
{
    fn from(
        value: CommandOrganizeApplyResponseV1ResultMoved,
    ) -> Vec<CommandOrganizeApplyResponseV1ResultMovedItem> {
        value.0
    }
}

impl Serialize for CommandOrganizeApplyResponseV1ResultMoved {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `result.moved[]` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOrganizeApplyResponseV1ResultMovedItem {
    pub source: CommandOrganizeApplyResponseV1ResultMovedItemSource,
    pub destination: CommandOrganizeApplyResponseV1ResultMovedItemDestination,
    pub backup: CommandOrganizeApplyResponseV1ResultMovedItemBackup,
}

/// `result.moved[].source` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandOrganizeApplyResponseV1ResultMovedItemSource(String);

impl CommandOrganizeApplyResponseV1ResultMovedItemSource {
    pub const MAX_CHARS: usize = 255;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyResponseV1ResultMovedItemSource",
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

impl TryFrom<String> for CommandOrganizeApplyResponseV1ResultMovedItemSource {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandOrganizeApplyResponseV1ResultMovedItemSource> for String {
    fn from(value: CommandOrganizeApplyResponseV1ResultMovedItemSource) -> String {
        value.0
    }
}

impl fmt::Display for CommandOrganizeApplyResponseV1ResultMovedItemSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandOrganizeApplyResponseV1ResultMovedItemSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `result.moved[].destination` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandOrganizeApplyResponseV1ResultMovedItemDestination(String);

impl CommandOrganizeApplyResponseV1ResultMovedItemDestination {
    pub const MAX_CHARS: usize = 1024;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyResponseV1ResultMovedItemDestination",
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

impl TryFrom<String> for CommandOrganizeApplyResponseV1ResultMovedItemDestination {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandOrganizeApplyResponseV1ResultMovedItemDestination> for String {
    fn from(value: CommandOrganizeApplyResponseV1ResultMovedItemDestination) -> String {
        value.0
    }
}

impl fmt::Display for CommandOrganizeApplyResponseV1ResultMovedItemDestination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandOrganizeApplyResponseV1ResultMovedItemDestination {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `result.moved[].backup` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandOrganizeApplyResponseV1ResultMovedItemBackup(String);

impl CommandOrganizeApplyResponseV1ResultMovedItemBackup {
    pub const MAX_CHARS: usize = 1024;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyResponseV1ResultMovedItemBackup",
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

impl TryFrom<String> for CommandOrganizeApplyResponseV1ResultMovedItemBackup {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandOrganizeApplyResponseV1ResultMovedItemBackup> for String {
    fn from(value: CommandOrganizeApplyResponseV1ResultMovedItemBackup) -> String {
        value.0
    }
}

impl fmt::Display for CommandOrganizeApplyResponseV1ResultMovedItemBackup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandOrganizeApplyResponseV1ResultMovedItemBackup {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `result.failed` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandOrganizeApplyResponseV1ResultFailed(String);

impl CommandOrganizeApplyResponseV1ResultFailed {
    pub const MAX_CHARS: usize = 255;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyResponseV1ResultFailed",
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

impl TryFrom<String> for CommandOrganizeApplyResponseV1ResultFailed {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandOrganizeApplyResponseV1ResultFailed> for String {
    fn from(value: CommandOrganizeApplyResponseV1ResultFailed) -> String {
        value.0
    }
}

impl fmt::Display for CommandOrganizeApplyResponseV1ResultFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandOrganizeApplyResponseV1ResultFailed {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `result.not_attempted` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommandOrganizeApplyResponseV1ResultNotAttemptedItem>")]
pub struct CommandOrganizeApplyResponseV1ResultNotAttempted(
    Vec<CommandOrganizeApplyResponseV1ResultNotAttemptedItem>,
);

impl CommandOrganizeApplyResponseV1ResultNotAttempted {
    pub const MAX_ITEMS: usize = 10000;

    pub fn new(
        items: Vec<CommandOrganizeApplyResponseV1ResultNotAttemptedItem>,
    ) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyResponseV1ResultNotAttempted",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommandOrganizeApplyResponseV1ResultNotAttemptedItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommandOrganizeApplyResponseV1ResultNotAttemptedItem> {
        self.0
    }
}

impl TryFrom<Vec<CommandOrganizeApplyResponseV1ResultNotAttemptedItem>>
    for CommandOrganizeApplyResponseV1ResultNotAttempted
{
    type Error = ContractError;

    fn try_from(
        items: Vec<CommandOrganizeApplyResponseV1ResultNotAttemptedItem>,
    ) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<CommandOrganizeApplyResponseV1ResultNotAttempted>
    for Vec<CommandOrganizeApplyResponseV1ResultNotAttemptedItem>
{
    fn from(
        value: CommandOrganizeApplyResponseV1ResultNotAttempted,
    ) -> Vec<CommandOrganizeApplyResponseV1ResultNotAttemptedItem> {
        value.0
    }
}

impl Serialize for CommandOrganizeApplyResponseV1ResultNotAttempted {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `result.not_attempted[]` in `urn:ads:command:organize.apply.response:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandOrganizeApplyResponseV1ResultNotAttemptedItem(String);

impl CommandOrganizeApplyResponseV1ResultNotAttemptedItem {
    pub const MAX_CHARS: usize = 255;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyResponseV1ResultNotAttemptedItem",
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

impl TryFrom<String> for CommandOrganizeApplyResponseV1ResultNotAttemptedItem {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandOrganizeApplyResponseV1ResultNotAttemptedItem> for String {
    fn from(value: CommandOrganizeApplyResponseV1ResultNotAttemptedItem) -> String {
        value.0
    }
}

impl fmt::Display for CommandOrganizeApplyResponseV1ResultNotAttemptedItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandOrganizeApplyResponseV1ResultNotAttemptedItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
