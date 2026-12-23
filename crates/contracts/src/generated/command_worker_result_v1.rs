// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.worker.result.v1.schema.json. Não edite à mão.

use std::fmt;
use std::num::NonZeroU64;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use crate::support;
use crate::support::{ContractError, JsonType, Literal, Pattern, Rule};

static COMMAND_WORKER_RESULT_V1_RULES: &[(&str, Rule)] = &[(
    "#/allOf/2/properties/params",
    Rule::Properties(&[(
        "params",
        Rule::AllOf(&[
            Rule::Type(&[JsonType::Object]),
            Rule::Properties(&[(
                "_meta",
                Rule::AllOf(&[
                    Rule::Type(&[JsonType::Object]),
                    Rule::Properties(&[("origin", Rule::Const(Literal::Str("remote")))]),
                ]),
            )]),
        ]),
    )]),
)];

/// Entregar o resultado de uma concessão. O trabalhador encerra a concessão que recebeu, uma única vez. O commit entregue fica no ramo worker/<lease_id> do repositório que o apelido nomeia; head_commit é nulo quando a tarefa não mudou arquivo. O resultado é uma alegação do trabalhador: sucesso leva a tarefa a review, nunca a done, e nada é aplicado na máquina principal. Concessão vencida, encerrada, revogada ou de outro aparelho é recusada pelo núcleo. A resposta é command.response:2.
///
/// `urn:ads:command:worker.result:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandWorkerResultV1Fields")]
pub struct CommandWorkerResultV1(CommandWorkerResultV1Fields);

/// The fields of [`CommandWorkerResultV1`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerResultV1Fields {
    pub jsonrpc: CommandWorkerResultV1Jsonrpc,
    pub id: CommonUlidV1,
    pub method: CommandWorkerResultV1Method,
    pub params: CommandWorkerResultV1Params,
}

impl CommandWorkerResultV1 {
    pub fn new(fields: CommandWorkerResultV1Fields) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandWorkerResultV1",
            &fields,
            COMMAND_WORKER_RESULT_V1_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandWorkerResultV1Fields {
        self.0
    }
}

impl Deref for CommandWorkerResultV1 {
    type Target = CommandWorkerResultV1Fields;

    fn deref(&self) -> &CommandWorkerResultV1Fields {
        &self.0
    }
}

impl TryFrom<CommandWorkerResultV1Fields> for CommandWorkerResultV1 {
    type Error = ContractError;

    fn try_from(fields: CommandWorkerResultV1Fields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandWorkerResultV1> for CommandWorkerResultV1Fields {
    fn from(value: CommandWorkerResultV1) -> CommandWorkerResultV1Fields {
        value.0
    }
}

impl Serialize for CommandWorkerResultV1 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `jsonrpc` in `urn:ads:command:worker.result:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandWorkerResultV1Jsonrpc;

impl CommandWorkerResultV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandWorkerResultV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandWorkerResultV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `method` in `urn:ads:command:worker.result:1`.
///
/// Always `"worker.result"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandWorkerResultV1Method;

impl CommandWorkerResultV1Method {
    pub const VALUE: &str = "worker.result";
}

impl Serialize for CommandWorkerResultV1Method {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandWorkerResultV1Method {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `params` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerResultV1Params {
    pub lease_id: CommonUlidV1,
    pub outcome: CommandWorkerResultV1ParamsOutcome,
    #[serde(rename = "_meta")]
    pub meta: CommandWorkerResultV1ParamsMeta,
}

/// `params.outcome` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum CommandWorkerResultV1ParamsOutcome {
    #[serde(rename = "succeeded")]
    Succeeded(CommandWorkerResultV1ParamsOutcomeSucceeded),
    #[serde(rename = "failed")]
    Failed(CommandWorkerResultV1ParamsOutcomeFailed),
}

/// `params.outcome|succeeded` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerResultV1ParamsOutcomeSucceeded {
    #[serde(deserialize_with = "support::nullable")]
    pub head_commit: Option<CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit>,
}

static COMMAND_WORKER_RESULT_V1_PARAMS_OUTCOME_SUCCEEDED_HEAD_COMMIT_PATTERN: Pattern =
    Pattern::new(r"^([0-9a-f]{40}|[0-9a-f]{64})$");

/// `params.outcome|succeeded.head_commit` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit(String);

impl CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        COMMAND_WORKER_RESULT_V1_PARAMS_OUTCOME_SUCCEEDED_HEAD_COMMIT_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit> for String {
    fn from(value: CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit) -> String {
        value.0
    }
}

impl fmt::Display for CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandWorkerResultV1ParamsOutcomeSucceededHeadCommit {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `params.outcome|failed` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerResultV1ParamsOutcomeFailed {
    pub reason: CommandWorkerResultV1ParamsOutcomeFailedReason,
}

/// `params.outcome|failed.reason` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandWorkerResultV1ParamsOutcomeFailedReason {
    #[serde(rename = "base_unavailable")]
    BaseUnavailable,
    #[serde(rename = "tool_unavailable")]
    ToolUnavailable,
    #[serde(rename = "tool_failed")]
    ToolFailed,
    #[serde(rename = "worker_stopped")]
    WorkerStopped,
}

impl CommandWorkerResultV1ParamsOutcomeFailedReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BaseUnavailable => "base_unavailable",
            Self::ToolUnavailable => "tool_unavailable",
            Self::ToolFailed => "tool_failed",
            Self::WorkerStopped => "worker_stopped",
        }
    }
}

static COMMAND_WORKER_RESULT_V1_PARAMS_META_RULES: &[(&str, Rule)] = &[(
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

/// `params._meta` in `urn:ads:command:worker.result:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandWorkerResultV1ParamsMetaFields")]
pub struct CommandWorkerResultV1ParamsMeta(CommandWorkerResultV1ParamsMetaFields);

/// The fields of [`CommandWorkerResultV1ParamsMeta`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerResultV1ParamsMetaFields {
    pub idempotency_key: CommonUlidV1,
    pub origin: CommandWorkerResultV1ParamsMetaOrigin,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub remote: Option<CommandWorkerResultV1ParamsMetaRemote>,
}

impl CommandWorkerResultV1ParamsMeta {
    pub fn new(fields: CommandWorkerResultV1ParamsMetaFields) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandWorkerResultV1ParamsMeta",
            &fields,
            COMMAND_WORKER_RESULT_V1_PARAMS_META_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandWorkerResultV1ParamsMetaFields {
        self.0
    }
}

impl Deref for CommandWorkerResultV1ParamsMeta {
    type Target = CommandWorkerResultV1ParamsMetaFields;

    fn deref(&self) -> &CommandWorkerResultV1ParamsMetaFields {
        &self.0
    }
}

impl TryFrom<CommandWorkerResultV1ParamsMetaFields> for CommandWorkerResultV1ParamsMeta {
    type Error = ContractError;

    fn try_from(fields: CommandWorkerResultV1ParamsMetaFields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandWorkerResultV1ParamsMeta> for CommandWorkerResultV1ParamsMetaFields {
    fn from(value: CommandWorkerResultV1ParamsMeta) -> CommandWorkerResultV1ParamsMetaFields {
        value.0
    }
}

impl Serialize for CommandWorkerResultV1ParamsMeta {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `params._meta.origin` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandWorkerResultV1ParamsMetaOrigin {
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "remote")]
    Remote,
}

impl CommandWorkerResultV1ParamsMetaOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// `params._meta.remote` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerResultV1ParamsMetaRemote {
    pub device_id: CommonIdV1,
    pub signature: CommandWorkerResultV1ParamsMetaRemoteSignature,
    pub nonce: CommandWorkerResultV1ParamsMetaRemoteNonce,
    pub counter: NonZeroU64,
    pub expires_at: CommonTimestampV1,
}

static COMMAND_WORKER_RESULT_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.signature` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandWorkerResultV1ParamsMetaRemoteSignature(String);

impl CommandWorkerResultV1ParamsMetaRemoteSignature {
    pub const MAX_CHARS: usize = 88;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandWorkerResultV1ParamsMetaRemoteSignature",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length == Self::MAX_CHARS
            && COMMAND_WORKER_RESULT_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandWorkerResultV1ParamsMetaRemoteSignature {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandWorkerResultV1ParamsMetaRemoteSignature> for String {
    fn from(value: CommandWorkerResultV1ParamsMetaRemoteSignature) -> String {
        value.0
    }
}

impl fmt::Display for CommandWorkerResultV1ParamsMetaRemoteSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandWorkerResultV1ParamsMetaRemoteSignature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static COMMAND_WORKER_RESULT_V1_PARAMS_META_REMOTE_NONCE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.nonce` in `urn:ads:command:worker.result:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandWorkerResultV1ParamsMetaRemoteNonce(String);

impl CommandWorkerResultV1ParamsMetaRemoteNonce {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandWorkerResultV1ParamsMetaRemoteNonce",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length >= 22 && COMMAND_WORKER_RESULT_V1_PARAMS_META_REMOTE_NONCE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandWorkerResultV1ParamsMetaRemoteNonce {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandWorkerResultV1ParamsMetaRemoteNonce> for String {
    fn from(value: CommandWorkerResultV1ParamsMetaRemoteNonce) -> String {
        value.0
    }
}

impl fmt::Display for CommandWorkerResultV1ParamsMetaRemoteNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandWorkerResultV1ParamsMetaRemoteNonce {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
