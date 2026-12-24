// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.worker.claim.v1.schema.json. Não edite à mão.

use std::fmt;
use std::num::NonZeroU64;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use super::common_workdir_alias_v1::CommonWorkdirAliasV1;
use crate::support;
use crate::support::{ContractError, JsonType, Literal, Pattern, Rule};

static COMMAND_WORKER_CLAIM_V1_RULES: &[(&str, Rule)] = &[(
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

/// Pedir uma tarefa como trabalhador. Um segundo computador do mesmo dono, inscrito com o papel de trabalhador, pede no máximo uma tarefa de uma fila. Só vale com origem remota: a identidade é o aparelho que assinou, nunca um campo do pedido. Apelidos e ferramentas dizem o que o trabalhador consegue atender e só reduzem o que a inscrição já permite. A repetição da mesma chave de idempotência devolve a mesma concessão. A resposta é worker.claim.response:1.
///
/// `urn:ads:command:worker.claim:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandWorkerClaimV1Fields")]
pub struct CommandWorkerClaimV1(CommandWorkerClaimV1Fields);

/// The fields of [`CommandWorkerClaimV1`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerClaimV1Fields {
    pub jsonrpc: CommandWorkerClaimV1Jsonrpc,
    pub id: CommonUlidV1,
    pub method: CommandWorkerClaimV1Method,
    pub params: CommandWorkerClaimV1Params,
}

impl CommandWorkerClaimV1 {
    pub fn new(fields: CommandWorkerClaimV1Fields) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandWorkerClaimV1",
            &fields,
            COMMAND_WORKER_CLAIM_V1_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandWorkerClaimV1Fields {
        self.0
    }
}

impl Deref for CommandWorkerClaimV1 {
    type Target = CommandWorkerClaimV1Fields;

    fn deref(&self) -> &CommandWorkerClaimV1Fields {
        &self.0
    }
}

impl TryFrom<CommandWorkerClaimV1Fields> for CommandWorkerClaimV1 {
    type Error = ContractError;

    fn try_from(fields: CommandWorkerClaimV1Fields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandWorkerClaimV1> for CommandWorkerClaimV1Fields {
    fn from(value: CommandWorkerClaimV1) -> CommandWorkerClaimV1Fields {
        value.0
    }
}

impl Serialize for CommandWorkerClaimV1 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `jsonrpc` in `urn:ads:command:worker.claim:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandWorkerClaimV1Jsonrpc;

impl CommandWorkerClaimV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandWorkerClaimV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandWorkerClaimV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `method` in `urn:ads:command:worker.claim:1`.
///
/// Always `"worker.claim"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandWorkerClaimV1Method;

impl CommandWorkerClaimV1Method {
    pub const VALUE: &str = "worker.claim";
}

impl Serialize for CommandWorkerClaimV1Method {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandWorkerClaimV1Method {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `params` in `urn:ads:command:worker.claim:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerClaimV1Params {
    pub queue_id: CommonIdV1,
    pub workspace_aliases: CommandWorkerClaimV1ParamsWorkspaceAliases,
    pub tools: CommandWorkerClaimV1ParamsTools,
    #[serde(rename = "_meta")]
    pub meta: CommandWorkerClaimV1ParamsMeta,
}

/// `params.workspace_aliases` in `urn:ads:command:worker.claim:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommonWorkdirAliasV1>")]
pub struct CommandWorkerClaimV1ParamsWorkspaceAliases(Vec<CommonWorkdirAliasV1>);

impl CommandWorkerClaimV1ParamsWorkspaceAliases {
    pub const MAX_ITEMS: usize = 64;

    pub fn new(items: Vec<CommonWorkdirAliasV1>) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "CommandWorkerClaimV1ParamsWorkspaceAliases",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommonWorkdirAliasV1] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommonWorkdirAliasV1> {
        self.0
    }
}

impl TryFrom<Vec<CommonWorkdirAliasV1>> for CommandWorkerClaimV1ParamsWorkspaceAliases {
    type Error = ContractError;

    fn try_from(items: Vec<CommonWorkdirAliasV1>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<CommandWorkerClaimV1ParamsWorkspaceAliases> for Vec<CommonWorkdirAliasV1> {
    fn from(value: CommandWorkerClaimV1ParamsWorkspaceAliases) -> Vec<CommonWorkdirAliasV1> {
        value.0
    }
}

impl Serialize for CommandWorkerClaimV1ParamsWorkspaceAliases {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `params.tools` in `urn:ads:command:worker.claim:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommonIdV1>")]
pub struct CommandWorkerClaimV1ParamsTools(Vec<CommonIdV1>);

impl CommandWorkerClaimV1ParamsTools {
    pub const MAX_ITEMS: usize = 16;

    pub fn new(items: Vec<CommonIdV1>) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "CommandWorkerClaimV1ParamsTools",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommonIdV1] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommonIdV1> {
        self.0
    }
}

impl TryFrom<Vec<CommonIdV1>> for CommandWorkerClaimV1ParamsTools {
    type Error = ContractError;

    fn try_from(items: Vec<CommonIdV1>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<CommandWorkerClaimV1ParamsTools> for Vec<CommonIdV1> {
    fn from(value: CommandWorkerClaimV1ParamsTools) -> Vec<CommonIdV1> {
        value.0
    }
}

impl Serialize for CommandWorkerClaimV1ParamsTools {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

static COMMAND_WORKER_CLAIM_V1_PARAMS_META_RULES: &[(&str, Rule)] = &[(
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

/// `params._meta` in `urn:ads:command:worker.claim:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandWorkerClaimV1ParamsMetaFields")]
pub struct CommandWorkerClaimV1ParamsMeta(CommandWorkerClaimV1ParamsMetaFields);

/// The fields of [`CommandWorkerClaimV1ParamsMeta`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerClaimV1ParamsMetaFields {
    pub idempotency_key: CommonUlidV1,
    pub origin: CommandWorkerClaimV1ParamsMetaOrigin,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub remote: Option<CommandWorkerClaimV1ParamsMetaRemote>,
}

impl CommandWorkerClaimV1ParamsMeta {
    pub fn new(fields: CommandWorkerClaimV1ParamsMetaFields) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandWorkerClaimV1ParamsMeta",
            &fields,
            COMMAND_WORKER_CLAIM_V1_PARAMS_META_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandWorkerClaimV1ParamsMetaFields {
        self.0
    }
}

impl Deref for CommandWorkerClaimV1ParamsMeta {
    type Target = CommandWorkerClaimV1ParamsMetaFields;

    fn deref(&self) -> &CommandWorkerClaimV1ParamsMetaFields {
        &self.0
    }
}

impl TryFrom<CommandWorkerClaimV1ParamsMetaFields> for CommandWorkerClaimV1ParamsMeta {
    type Error = ContractError;

    fn try_from(fields: CommandWorkerClaimV1ParamsMetaFields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandWorkerClaimV1ParamsMeta> for CommandWorkerClaimV1ParamsMetaFields {
    fn from(value: CommandWorkerClaimV1ParamsMeta) -> CommandWorkerClaimV1ParamsMetaFields {
        value.0
    }
}

impl Serialize for CommandWorkerClaimV1ParamsMeta {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `params._meta.origin` in `urn:ads:command:worker.claim:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandWorkerClaimV1ParamsMetaOrigin {
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "remote")]
    Remote,
}

impl CommandWorkerClaimV1ParamsMetaOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// `params._meta.remote` in `urn:ads:command:worker.claim:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandWorkerClaimV1ParamsMetaRemote {
    pub device_id: CommonIdV1,
    pub signature: CommandWorkerClaimV1ParamsMetaRemoteSignature,
    pub nonce: CommandWorkerClaimV1ParamsMetaRemoteNonce,
    pub counter: NonZeroU64,
    pub expires_at: CommonTimestampV1,
}

static COMMAND_WORKER_CLAIM_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.signature` in `urn:ads:command:worker.claim:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandWorkerClaimV1ParamsMetaRemoteSignature(String);

impl CommandWorkerClaimV1ParamsMetaRemoteSignature {
    pub const MAX_CHARS: usize = 88;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandWorkerClaimV1ParamsMetaRemoteSignature",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length == Self::MAX_CHARS
            && COMMAND_WORKER_CLAIM_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandWorkerClaimV1ParamsMetaRemoteSignature {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandWorkerClaimV1ParamsMetaRemoteSignature> for String {
    fn from(value: CommandWorkerClaimV1ParamsMetaRemoteSignature) -> String {
        value.0
    }
}

impl fmt::Display for CommandWorkerClaimV1ParamsMetaRemoteSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandWorkerClaimV1ParamsMetaRemoteSignature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static COMMAND_WORKER_CLAIM_V1_PARAMS_META_REMOTE_NONCE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.nonce` in `urn:ads:command:worker.claim:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandWorkerClaimV1ParamsMetaRemoteNonce(String);

impl CommandWorkerClaimV1ParamsMetaRemoteNonce {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandWorkerClaimV1ParamsMetaRemoteNonce",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length >= 22 && COMMAND_WORKER_CLAIM_V1_PARAMS_META_REMOTE_NONCE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandWorkerClaimV1ParamsMetaRemoteNonce {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandWorkerClaimV1ParamsMetaRemoteNonce> for String {
    fn from(value: CommandWorkerClaimV1ParamsMetaRemoteNonce) -> String {
        value.0
    }
}

impl fmt::Display for CommandWorkerClaimV1ParamsMetaRemoteNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandWorkerClaimV1ParamsMetaRemoteNonce {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
