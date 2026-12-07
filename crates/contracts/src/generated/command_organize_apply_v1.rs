// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.organize.apply.v1.schema.json. Não edite à mão.

use std::fmt;
use std::num::NonZeroU64;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_abspath_v2::CommonAbspathV2;
use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use super::record_organize_plan_v1::RecordOrganizePlanV1;
use crate::support;
use crate::support::{ContractError, Literal, Pattern, Rule};

/// Aplicar a organização de uma pasta. O dono consente, item a item e pelo nome de origem, os movimentos do plano de organização que viu. O núcleo descarta qualquer consentimento que o plano traga, confere que a pasta é a mesma do plano e que não mudou desde o ensaio, e só então copia cada item consentido para a cópia de segurança, move e confere. Lista de consentidos vazia é recusada. Não entra na cache de idempotência: repetir o pedido depois de aplicado é recusado porque a pasta mudou. A resposta aceita é command.organize.apply.response:1; a recusa volta como command.response:2 com error.
///
/// `urn:ads:command:organize.apply:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOrganizeApplyV1 {
    pub jsonrpc: CommandOrganizeApplyV1Jsonrpc,
    pub id: CommonUlidV1,
    pub method: CommandOrganizeApplyV1Method,
    pub params: CommandOrganizeApplyV1Params,
}

/// `jsonrpc` in `urn:ads:command:organize.apply:1`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandOrganizeApplyV1Jsonrpc;

impl CommandOrganizeApplyV1Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandOrganizeApplyV1Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandOrganizeApplyV1Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `method` in `urn:ads:command:organize.apply:1`.
///
/// Always `"organize.apply"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandOrganizeApplyV1Method;

impl CommandOrganizeApplyV1Method {
    pub const VALUE: &str = "organize.apply";
}

impl Serialize for CommandOrganizeApplyV1Method {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandOrganizeApplyV1Method {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `params` in `urn:ads:command:organize.apply:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOrganizeApplyV1Params {
    pub root: CommonAbspathV2,
    pub plan: RecordOrganizePlanV1,
    pub consented: CommandOrganizeApplyV1ParamsConsented,
    #[serde(rename = "_meta")]
    pub meta: CommandOrganizeApplyV1ParamsMeta,
}

/// `params.consented` in `urn:ads:command:organize.apply:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommandOrganizeApplyV1ParamsConsentedItem>")]
pub struct CommandOrganizeApplyV1ParamsConsented(Vec<CommandOrganizeApplyV1ParamsConsentedItem>);

impl CommandOrganizeApplyV1ParamsConsented {
    pub const MAX_ITEMS: usize = 10000;

    pub fn new(
        items: Vec<CommandOrganizeApplyV1ParamsConsentedItem>,
    ) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyV1ParamsConsented",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommandOrganizeApplyV1ParamsConsentedItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommandOrganizeApplyV1ParamsConsentedItem> {
        self.0
    }
}

impl TryFrom<Vec<CommandOrganizeApplyV1ParamsConsentedItem>>
    for CommandOrganizeApplyV1ParamsConsented
{
    type Error = ContractError;

    fn try_from(
        items: Vec<CommandOrganizeApplyV1ParamsConsentedItem>,
    ) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<CommandOrganizeApplyV1ParamsConsented>
    for Vec<CommandOrganizeApplyV1ParamsConsentedItem>
{
    fn from(
        value: CommandOrganizeApplyV1ParamsConsented,
    ) -> Vec<CommandOrganizeApplyV1ParamsConsentedItem> {
        value.0
    }
}

impl Serialize for CommandOrganizeApplyV1ParamsConsented {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `params.consented[]` in `urn:ads:command:organize.apply:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandOrganizeApplyV1ParamsConsentedItem(String);

impl CommandOrganizeApplyV1ParamsConsentedItem {
    pub const MAX_CHARS: usize = 255;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyV1ParamsConsentedItem",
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

impl TryFrom<String> for CommandOrganizeApplyV1ParamsConsentedItem {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandOrganizeApplyV1ParamsConsentedItem> for String {
    fn from(value: CommandOrganizeApplyV1ParamsConsentedItem) -> String {
        value.0
    }
}

impl fmt::Display for CommandOrganizeApplyV1ParamsConsentedItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandOrganizeApplyV1ParamsConsentedItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static COMMAND_ORGANIZE_APPLY_V1_PARAMS_META_RULES: &[(&str, Rule)] = &[(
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

/// `params._meta` in `urn:ads:command:organize.apply:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandOrganizeApplyV1ParamsMetaFields")]
pub struct CommandOrganizeApplyV1ParamsMeta(CommandOrganizeApplyV1ParamsMetaFields);

/// The fields of [`CommandOrganizeApplyV1ParamsMeta`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOrganizeApplyV1ParamsMetaFields {
    pub idempotency_key: CommonUlidV1,
    pub origin: CommandOrganizeApplyV1ParamsMetaOrigin,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub remote: Option<CommandOrganizeApplyV1ParamsMetaRemote>,
}

impl CommandOrganizeApplyV1ParamsMeta {
    pub fn new(fields: CommandOrganizeApplyV1ParamsMetaFields) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandOrganizeApplyV1ParamsMeta",
            &fields,
            COMMAND_ORGANIZE_APPLY_V1_PARAMS_META_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandOrganizeApplyV1ParamsMetaFields {
        self.0
    }
}

impl Deref for CommandOrganizeApplyV1ParamsMeta {
    type Target = CommandOrganizeApplyV1ParamsMetaFields;

    fn deref(&self) -> &CommandOrganizeApplyV1ParamsMetaFields {
        &self.0
    }
}

impl TryFrom<CommandOrganizeApplyV1ParamsMetaFields> for CommandOrganizeApplyV1ParamsMeta {
    type Error = ContractError;

    fn try_from(fields: CommandOrganizeApplyV1ParamsMetaFields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandOrganizeApplyV1ParamsMeta> for CommandOrganizeApplyV1ParamsMetaFields {
    fn from(value: CommandOrganizeApplyV1ParamsMeta) -> CommandOrganizeApplyV1ParamsMetaFields {
        value.0
    }
}

impl Serialize for CommandOrganizeApplyV1ParamsMeta {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `params._meta.origin` in `urn:ads:command:organize.apply:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandOrganizeApplyV1ParamsMetaOrigin {
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "remote")]
    Remote,
}

impl CommandOrganizeApplyV1ParamsMetaOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// `params._meta.remote` in `urn:ads:command:organize.apply:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandOrganizeApplyV1ParamsMetaRemote {
    pub device_id: CommonIdV1,
    pub signature: CommandOrganizeApplyV1ParamsMetaRemoteSignature,
    pub nonce: CommandOrganizeApplyV1ParamsMetaRemoteNonce,
    pub counter: NonZeroU64,
    pub expires_at: CommonTimestampV1,
}

static COMMAND_ORGANIZE_APPLY_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.signature` in `urn:ads:command:organize.apply:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandOrganizeApplyV1ParamsMetaRemoteSignature(String);

impl CommandOrganizeApplyV1ParamsMetaRemoteSignature {
    pub const MAX_CHARS: usize = 88;

    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyV1ParamsMetaRemoteSignature",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length == Self::MAX_CHARS
            && COMMAND_ORGANIZE_APPLY_V1_PARAMS_META_REMOTE_SIGNATURE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandOrganizeApplyV1ParamsMetaRemoteSignature {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandOrganizeApplyV1ParamsMetaRemoteSignature> for String {
    fn from(value: CommandOrganizeApplyV1ParamsMetaRemoteSignature) -> String {
        value.0
    }
}

impl fmt::Display for CommandOrganizeApplyV1ParamsMetaRemoteSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandOrganizeApplyV1ParamsMetaRemoteSignature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

static COMMAND_ORGANIZE_APPLY_V1_PARAMS_META_REMOTE_NONCE_PATTERN: Pattern =
    Pattern::new(r"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$");

/// `params._meta.remote.nonce` in `urn:ads:command:organize.apply:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandOrganizeApplyV1ParamsMetaRemoteNonce(String);

impl CommandOrganizeApplyV1ParamsMetaRemoteNonce {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "CommandOrganizeApplyV1ParamsMetaRemoteNonce",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        let length = text.chars().count();
        length >= 22 && COMMAND_ORGANIZE_APPLY_V1_PARAMS_META_REMOTE_NONCE_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CommandOrganizeApplyV1ParamsMetaRemoteNonce {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<CommandOrganizeApplyV1ParamsMetaRemoteNonce> for String {
    fn from(value: CommandOrganizeApplyV1ParamsMetaRemoteNonce) -> String {
        value.0
    }
}

impl fmt::Display for CommandOrganizeApplyV1ParamsMetaRemoteNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for CommandOrganizeApplyV1ParamsMetaRemoteNonce {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
