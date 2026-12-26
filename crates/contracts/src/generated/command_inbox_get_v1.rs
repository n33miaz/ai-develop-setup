// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.inbox.get.v1.schema.json. Não edite à mão.

use std::fmt;
use std::num::NonZeroU64;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use crate::support;
use crate::support::{ContractError, Literal, Pattern, Rule};

/// Ler as contagens da caixa de entrada. Pede ao núcleo as contagens da caixa de entrada do dono. Só leitura: não muda nada no núcleo e não entra na cache de idempotência. A resposta aceita é command.inbox.get.response:1.
///
/// `urn:ads:command:inbox.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandInboxGetV1 {
    pub jsonrpc: CommandInboxGetV1Jsonrpc,
    pub id: CommonUlidV1,
    pub method: CommandInboxGetV1Method,
    pub params: CommandInboxGetV1Params,
}

/// `jsonrpc` in `urn:ads:command:inbox.get:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandInboxGetV1Jsonrpc;

impl CommandInboxGetV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandInboxGetV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandInboxGetV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `method` in `urn:ads:command:inbox.get:1`.
///
/// Always `"inbox.get"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandInboxGetV1Method;

impl CommandInboxGetV1Method {
    pub const VALUE: &str = "inbox.get";
}

impl Serialize for CommandInboxGetV1Method {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandInboxGetV1Method {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `params` in `urn:ads:command:inbox.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandInboxGetV1Params {
    #[serde(rename = "_meta")]
    pub meta: CommandInboxGetV1ParamsMeta,
}

static COMMAND_INBOX_GET_V1_PARAMS_META_RULES: &[(&str, Rule)] = &[(
    "#/properties/params/properties/_meta/if",
    Rule::If {
        when: &Rule::AllOf(&[
            Rule::Properties(&[("origin", Rule::Const(Literal::Str("remote")))]),
            Rule::Required(&["origin"]),
        ]),
        then: Some(&Rule::Required(&["remote"])),
        otherwise: Some(&Rule::Not(&Rule::Required(&["remote"]))),
    },
)];

/// `params._meta` in `urn:ads:command:inbox.get:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandInboxGetV1ParamsMetaFields")]
pub struct CommandInboxGetV1ParamsMeta(CommandInboxGetV1ParamsMetaFields);

/// The fields of [`CommandInboxGetV1ParamsMeta`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandInboxGetV1ParamsMetaFields {
    pub idempotency_key: CommonUlidV1,
    pub origin: CommandInboxGetV1ParamsMetaOrigin,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub remote: Option<CommandInboxGetV1ParamsMetaRemote>,
}

impl CommandInboxGetV1ParamsMeta {
    pub fn new(fields: CommandInboxGetV1ParamsMetaFields) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandInboxGetV1ParamsMeta",
            &fields,
            COMMAND_INBOX_GET_V1_PARAMS_META_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandInboxGetV1ParamsMetaFields {
        self.0
    }
}

impl Deref for CommandInboxGetV1ParamsMeta {
    type Target = CommandInboxGetV1ParamsMetaFields;

    fn deref(&self) -> &CommandInboxGetV1ParamsMetaFields {
        &self.0
    }
}

impl TryFrom<CommandInboxGetV1ParamsMetaFields> for CommandInboxGetV1ParamsMeta {
    type Error = ContractError;

    fn try_from(fields: CommandInboxGetV1ParamsMetaFields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandInboxGetV1ParamsMeta> for CommandInboxGetV1ParamsMetaFields {
    fn from(value: CommandInboxGetV1ParamsMeta) -> CommandInboxGetV1ParamsMetaFields {
        value.0
    }
}

impl Serialize for CommandInboxGetV1ParamsMeta {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `params._meta.origin` in `urn:ads:command:inbox.get:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandInboxGetV1ParamsMetaOrigin {
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "remote")]
    Remote,
}

impl CommandInboxGetV1ParamsMetaOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// `params._meta.remote` in `urn:ads:command:inbox.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandInboxGetV1ParamsMetaRemote {
    pub device_id: CommonIdV1,
    pub signature: CommandInboxGetV1ParamsMetaRemoteSignature,
    pub nonce: CommandInboxGetV1ParamsMetaRemoteNonce,
    pub counter: NonZeroU64,
    pub expires_at: CommonTimestampV1,
}

static COMMAND_INBOX_GET_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.signature` in `urn:ads:command:inbox.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandInboxGetV1ParamsMetaRemoteSignature(String);

impl CommandInboxGetV1ParamsMetaRemoteSignature {
    pub const MAX_CHARS: usize = 88;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandInboxGetV1ParamsMetaRemoteSignature",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length == Self::MAX_CHARS
            && COMMAND_INBOX_GET_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandInboxGetV1ParamsMetaRemoteSignature {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandInboxGetV1ParamsMetaRemoteSignature> for String {
    fn from(value: CommandInboxGetV1ParamsMetaRemoteSignature) -> String {
        value.0
    }
}

impl fmt::Display for CommandInboxGetV1ParamsMetaRemoteSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandInboxGetV1ParamsMetaRemoteSignature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static COMMAND_INBOX_GET_V1_PARAMS_META_REMOTE_NONCE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.nonce` in `urn:ads:command:inbox.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandInboxGetV1ParamsMetaRemoteNonce(String);

impl CommandInboxGetV1ParamsMetaRemoteNonce {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandInboxGetV1ParamsMetaRemoteNonce",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length >= 22 && COMMAND_INBOX_GET_V1_PARAMS_META_REMOTE_NONCE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandInboxGetV1ParamsMetaRemoteNonce {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandInboxGetV1ParamsMetaRemoteNonce> for String {
    fn from(value: CommandInboxGetV1ParamsMetaRemoteNonce) -> String {
        value.0
    }
}

impl fmt::Display for CommandInboxGetV1ParamsMetaRemoteNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandInboxGetV1ParamsMetaRemoteNonce {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
