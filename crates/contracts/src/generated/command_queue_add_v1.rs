// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.queue.add.v1.schema.json. Não edite à mão.

use std::fmt;
use std::num::NonZeroU64;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_id_v1::CommonIdV1;
use super::common_queue_task_title_v1::CommonQueueTaskTitleV1;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use super::common_workdir_alias_v1::CommonWorkdirAliasV1;
use crate::support;
use crate::support::{ContractError, Literal, Pattern, Rule};

/// Adicionar tarefa à fila. O dono pede, pela interface local, uma tarefa manual para a fila: o texto (o título que o registro da tarefa mostra), o apelido da pasta de trabalho e a ferramenta. A chave de idempotência do pedido é a origem manual da tarefa, e o núcleo gera o id da tarefa. A adição vale com a fila parada ou ligada, grava queue.task_created:4 no log de auditoria sob os limites e janelas da política da fila e não abre sessão. A resposta é command.response:2; o fato fica no evento.
///
/// `urn:ads:command:queue.add:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandQueueAddV1 {
    pub jsonrpc: CommandQueueAddV1Jsonrpc,
    pub id: CommonUlidV1,
    pub method: CommandQueueAddV1Method,
    pub params: CommandQueueAddV1Params,
}

/// `jsonrpc` in `urn:ads:command:queue.add:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandQueueAddV1Jsonrpc;

impl CommandQueueAddV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandQueueAddV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandQueueAddV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `method` in `urn:ads:command:queue.add:1`.
///
/// Always `"queue.add"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandQueueAddV1Method;

impl CommandQueueAddV1Method {
    pub const VALUE: &str = "queue.add";
}

impl Serialize for CommandQueueAddV1Method {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandQueueAddV1Method {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `params` in `urn:ads:command:queue.add:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandQueueAddV1Params {
    pub queue_id: CommonIdV1,
    pub title: CommonQueueTaskTitleV1,
    pub workspace_alias: CommonWorkdirAliasV1,
    pub tool: CommonIdV1,
    #[serde(rename = "_meta")]
    pub meta: CommandQueueAddV1ParamsMeta,
}

static COMMAND_QUEUE_ADD_V1_PARAMS_META_RULES: &[(&str, Rule)] = &[(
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

/// `params._meta` in `urn:ads:command:queue.add:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandQueueAddV1ParamsMetaFields")]
pub struct CommandQueueAddV1ParamsMeta(CommandQueueAddV1ParamsMetaFields);

/// The fields of [`CommandQueueAddV1ParamsMeta`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandQueueAddV1ParamsMetaFields {
    pub idempotency_key: CommonUlidV1,
    pub origin: CommandQueueAddV1ParamsMetaOrigin,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub remote: Option<CommandQueueAddV1ParamsMetaRemote>,
}

impl CommandQueueAddV1ParamsMeta {
    pub fn new(fields: CommandQueueAddV1ParamsMetaFields) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandQueueAddV1ParamsMeta",
            &fields,
            COMMAND_QUEUE_ADD_V1_PARAMS_META_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandQueueAddV1ParamsMetaFields {
        self.0
    }
}

impl Deref for CommandQueueAddV1ParamsMeta {
    type Target = CommandQueueAddV1ParamsMetaFields;

    fn deref(&self) -> &CommandQueueAddV1ParamsMetaFields {
        &self.0
    }
}

impl TryFrom<CommandQueueAddV1ParamsMetaFields> for CommandQueueAddV1ParamsMeta {
    type Error = ContractError;

    fn try_from(fields: CommandQueueAddV1ParamsMetaFields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandQueueAddV1ParamsMeta> for CommandQueueAddV1ParamsMetaFields {
    fn from(value: CommandQueueAddV1ParamsMeta) -> CommandQueueAddV1ParamsMetaFields {
        value.0
    }
}

impl Serialize for CommandQueueAddV1ParamsMeta {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `params._meta.origin` in `urn:ads:command:queue.add:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandQueueAddV1ParamsMetaOrigin {
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "remote")]
    Remote,
}

impl CommandQueueAddV1ParamsMetaOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// `params._meta.remote` in `urn:ads:command:queue.add:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandQueueAddV1ParamsMetaRemote {
    pub device_id: CommonIdV1,
    pub signature: CommandQueueAddV1ParamsMetaRemoteSignature,
    pub nonce: CommandQueueAddV1ParamsMetaRemoteNonce,
    pub counter: NonZeroU64,
    pub expires_at: CommonTimestampV1,
}

static COMMAND_QUEUE_ADD_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.signature` in `urn:ads:command:queue.add:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandQueueAddV1ParamsMetaRemoteSignature(String);

impl CommandQueueAddV1ParamsMetaRemoteSignature {
    pub const MAX_CHARS: usize = 88;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandQueueAddV1ParamsMetaRemoteSignature",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length == Self::MAX_CHARS
            && COMMAND_QUEUE_ADD_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandQueueAddV1ParamsMetaRemoteSignature {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandQueueAddV1ParamsMetaRemoteSignature> for String {
    fn from(value: CommandQueueAddV1ParamsMetaRemoteSignature) -> String {
        value.0
    }
}

impl fmt::Display for CommandQueueAddV1ParamsMetaRemoteSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandQueueAddV1ParamsMetaRemoteSignature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static COMMAND_QUEUE_ADD_V1_PARAMS_META_REMOTE_NONCE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.nonce` in `urn:ads:command:queue.add:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandQueueAddV1ParamsMetaRemoteNonce(String);

impl CommandQueueAddV1ParamsMetaRemoteNonce {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandQueueAddV1ParamsMetaRemoteNonce",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length >= 22 && COMMAND_QUEUE_ADD_V1_PARAMS_META_REMOTE_NONCE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandQueueAddV1ParamsMetaRemoteNonce {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandQueueAddV1ParamsMetaRemoteNonce> for String {
    fn from(value: CommandQueueAddV1ParamsMetaRemoteNonce) -> String {
        value.0
    }
}

impl fmt::Display for CommandQueueAddV1ParamsMetaRemoteNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandQueueAddV1ParamsMetaRemoteNonce {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
