// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.usage.get.v1.schema.json. Não edite à mão.

use std::fmt;
use std::num::NonZeroU64;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use crate::support;
use crate::support::{ContractError, Literal, Pattern, Rule};

/// Ler uso, cota e orçamento. Pede ao núcleo o uso e a cota observados por conta e o estado do orçamento mensal. Só leitura: não muda nada no núcleo, não entra na cache de idempotência e não lê credencial. A resposta aceita é command.usage.get.response:1.
///
/// `urn:ads:command:usage.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetV1 {
    pub jsonrpc: CommandUsageGetV1Jsonrpc,
    pub id: CommonUlidV1,
    pub method: CommandUsageGetV1Method,
    pub params: CommandUsageGetV1Params,
}

/// `jsonrpc` in `urn:ads:command:usage.get:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandUsageGetV1Jsonrpc;

impl CommandUsageGetV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandUsageGetV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandUsageGetV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `method` in `urn:ads:command:usage.get:1`.
///
/// Always `"usage.get"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandUsageGetV1Method;

impl CommandUsageGetV1Method {
    pub const VALUE: &str = "usage.get";
}

impl Serialize for CommandUsageGetV1Method {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandUsageGetV1Method {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `params` in `urn:ads:command:usage.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetV1Params {
    #[serde(rename = "_meta")]
    pub meta: CommandUsageGetV1ParamsMeta,
}

static COMMAND_USAGE_GET_V1_PARAMS_META_RULES: &[(&str, Rule)] = &[(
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

/// `params._meta` in `urn:ads:command:usage.get:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandUsageGetV1ParamsMetaFields")]
pub struct CommandUsageGetV1ParamsMeta(CommandUsageGetV1ParamsMetaFields);

/// The fields of [`CommandUsageGetV1ParamsMeta`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetV1ParamsMetaFields {
    pub idempotency_key: CommonUlidV1,
    pub origin: CommandUsageGetV1ParamsMetaOrigin,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub remote: Option<CommandUsageGetV1ParamsMetaRemote>,
}

impl CommandUsageGetV1ParamsMeta {
    pub fn new(fields: CommandUsageGetV1ParamsMetaFields) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandUsageGetV1ParamsMeta",
            &fields,
            COMMAND_USAGE_GET_V1_PARAMS_META_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandUsageGetV1ParamsMetaFields {
        self.0
    }
}

impl Deref for CommandUsageGetV1ParamsMeta {
    type Target = CommandUsageGetV1ParamsMetaFields;

    fn deref(&self) -> &CommandUsageGetV1ParamsMetaFields {
        &self.0
    }
}

impl TryFrom<CommandUsageGetV1ParamsMetaFields> for CommandUsageGetV1ParamsMeta {
    type Error = ContractError;

    fn try_from(fields: CommandUsageGetV1ParamsMetaFields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandUsageGetV1ParamsMeta> for CommandUsageGetV1ParamsMetaFields {
    fn from(value: CommandUsageGetV1ParamsMeta) -> CommandUsageGetV1ParamsMetaFields {
        value.0
    }
}

impl Serialize for CommandUsageGetV1ParamsMeta {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `params._meta.origin` in `urn:ads:command:usage.get:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandUsageGetV1ParamsMetaOrigin {
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "remote")]
    Remote,
}

impl CommandUsageGetV1ParamsMetaOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// `params._meta.remote` in `urn:ads:command:usage.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandUsageGetV1ParamsMetaRemote {
    pub device_id: CommonIdV1,
    pub signature: CommandUsageGetV1ParamsMetaRemoteSignature,
    pub nonce: CommandUsageGetV1ParamsMetaRemoteNonce,
    pub counter: NonZeroU64,
    pub expires_at: CommonTimestampV1,
}

static COMMAND_USAGE_GET_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.signature` in `urn:ads:command:usage.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandUsageGetV1ParamsMetaRemoteSignature(String);

impl CommandUsageGetV1ParamsMetaRemoteSignature {
    pub const MAX_CHARS: usize = 88;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandUsageGetV1ParamsMetaRemoteSignature",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length == Self::MAX_CHARS
            && COMMAND_USAGE_GET_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandUsageGetV1ParamsMetaRemoteSignature {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandUsageGetV1ParamsMetaRemoteSignature> for String {
    fn from(value: CommandUsageGetV1ParamsMetaRemoteSignature) -> String {
        value.0
    }
}

impl fmt::Display for CommandUsageGetV1ParamsMetaRemoteSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandUsageGetV1ParamsMetaRemoteSignature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static COMMAND_USAGE_GET_V1_PARAMS_META_REMOTE_NONCE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.nonce` in `urn:ads:command:usage.get:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandUsageGetV1ParamsMetaRemoteNonce(String);

impl CommandUsageGetV1ParamsMetaRemoteNonce {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandUsageGetV1ParamsMetaRemoteNonce",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length >= 22 && COMMAND_USAGE_GET_V1_PARAMS_META_REMOTE_NONCE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandUsageGetV1ParamsMetaRemoteNonce {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandUsageGetV1ParamsMetaRemoteNonce> for String {
    fn from(value: CommandUsageGetV1ParamsMetaRemoteNonce) -> String {
        value.0
    }
}

impl fmt::Display for CommandUsageGetV1ParamsMetaRemoteNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandUsageGetV1ParamsMetaRemoteNonce {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
