// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/event.worker.enrolled.v1.schema.json. Não edite à mão.

use std::fmt;
use std::num::NonZeroU64;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_actor_v1::CommonActorV1;
use super::common_data_class_v1::CommonDataClassV1;
use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use super::common_workdir_alias_v1::CommonWorkdirAliasV1;
use crate::support;
use crate::support::{ContractError, JsonType, Literal, Pattern, Rule};

static EVENT_WORKER_ENROLLED_V1_RULES: &[(&str, Rule)] = &[(
    "#/allOf/1/properties/actor",
    Rule::Properties(&[(
        "actor",
        Rule::AllOf(&[
            Rule::Type(&[JsonType::Object]),
            Rule::Properties(&[("kind", Rule::Const(Literal::Str("device")))]),
        ]),
    )]),
)];

/// Trabalhador inscrito. O dono inscreveu, na máquina principal, um segundo computador com o papel de trabalhador. Registra a chave pública de assinatura e tudo o que o aparelho pode receber; o que não está aqui é negado.
///
/// `urn:ads:event:worker.enrolled:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "EventWorkerEnrolledV1Fields")]
pub struct EventWorkerEnrolledV1(EventWorkerEnrolledV1Fields);

/// The fields of [`EventWorkerEnrolledV1`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventWorkerEnrolledV1Fields {
    pub id: CommonUlidV1,
    pub r#type: EventWorkerEnrolledV1Type,
    pub ts: CommonTimestampV1,
    pub stream: EventWorkerEnrolledV1Stream,
    pub seq: NonZeroU64,
    pub actor: CommonActorV1,
    #[serde(deserialize_with = "support::nullable")]
    pub cause: Option<CommonUlidV1>,
    pub data_class: CommonDataClassV1,
    pub data: EventWorkerEnrolledV1Data,
}

impl EventWorkerEnrolledV1 {
    pub fn new(fields: EventWorkerEnrolledV1Fields) -> Result<Self, ContractError> {
        support::check_rules(
            "EventWorkerEnrolledV1",
            &fields,
            EVENT_WORKER_ENROLLED_V1_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> EventWorkerEnrolledV1Fields {
        self.0
    }
}

impl Deref for EventWorkerEnrolledV1 {
    type Target = EventWorkerEnrolledV1Fields;

    fn deref(&self) -> &EventWorkerEnrolledV1Fields {
        &self.0
    }
}

impl TryFrom<EventWorkerEnrolledV1Fields> for EventWorkerEnrolledV1 {
    type Error = ContractError;

    fn try_from(fields: EventWorkerEnrolledV1Fields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<EventWorkerEnrolledV1> for EventWorkerEnrolledV1Fields {
    fn from(value: EventWorkerEnrolledV1) -> EventWorkerEnrolledV1Fields {
        value.0
    }
}

impl Serialize for EventWorkerEnrolledV1 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `type` in `urn:ads:event:worker.enrolled:1`.
///
/// Always `"urn:ads:event:worker.enrolled:1"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EventWorkerEnrolledV1Type;

impl EventWorkerEnrolledV1Type {
    pub const VALUE: &str = "urn:ads:event:worker.enrolled:1";
}

impl Serialize for EventWorkerEnrolledV1Type {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for EventWorkerEnrolledV1Type {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `stream` in `urn:ads:event:worker.enrolled:1`.
///
/// Always `"worker/registry"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EventWorkerEnrolledV1Stream;

impl EventWorkerEnrolledV1Stream {
    pub const VALUE: &str = "worker/registry";
}

impl Serialize for EventWorkerEnrolledV1Stream {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for EventWorkerEnrolledV1Stream {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `data` in `urn:ads:event:worker.enrolled:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventWorkerEnrolledV1Data {
    pub device_id: CommonIdV1,
    pub owner_id: CommonIdV1,
    pub via: EventWorkerEnrolledV1DataVia,
    pub signing_key: EventWorkerEnrolledV1DataSigningKey,
    pub queues: EventWorkerEnrolledV1DataQueues,
    pub workspace_aliases: EventWorkerEnrolledV1DataWorkspaceAliases,
    pub tools: EventWorkerEnrolledV1DataTools,
    #[serde(deserialize_with = "support::nullable")]
    pub max_leases: Option<EventWorkerEnrolledV1DataMaxLeases>,
}

/// `data.via` in `urn:ads:event:worker.enrolled:1`.
///
/// Always `"local_ui"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EventWorkerEnrolledV1DataVia;

impl EventWorkerEnrolledV1DataVia {
    pub const VALUE: &str = "local_ui";
}

impl Serialize for EventWorkerEnrolledV1DataVia {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for EventWorkerEnrolledV1DataVia {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

static EVENT_WORKER_ENROLLED_V1_DATA_SIGNING_KEY_PATTERN: Pattern =
    Pattern::new(r"^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$");

/// Chave pública Ed25519 do aparelho: 32 bytes em base64, na única forma canônica.
///
/// `data.signing_key` in `urn:ads:event:worker.enrolled:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct EventWorkerEnrolledV1DataSigningKey(String);

impl EventWorkerEnrolledV1DataSigningKey {
    pub fn new(text: impl Into<String>) -> Result<Self, ContractError> {
        let text = text.into();
        if Self::accepts(&text) {
            Ok(Self(text))
        } else {
            Err(ContractError::new(
                "EventWorkerEnrolledV1DataSigningKey",
                text,
            ))
        }
    }

    fn accepts(text: &str) -> bool {
        EVENT_WORKER_ENROLLED_V1_DATA_SIGNING_KEY_PATTERN.matches(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for EventWorkerEnrolledV1DataSigningKey {
    type Error = ContractError;

    fn try_from(text: String) -> Result<Self, ContractError> {
        Self::new(text)
    }
}

impl From<EventWorkerEnrolledV1DataSigningKey> for String {
    fn from(value: EventWorkerEnrolledV1DataSigningKey) -> String {
        value.0
    }
}

impl fmt::Display for EventWorkerEnrolledV1DataSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for EventWorkerEnrolledV1DataSigningKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// `data.queues` in `urn:ads:event:worker.enrolled:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommonIdV1>")]
pub struct EventWorkerEnrolledV1DataQueues(Vec<CommonIdV1>);

impl EventWorkerEnrolledV1DataQueues {
    pub const MAX_ITEMS: usize = 64;

    pub fn new(items: Vec<CommonIdV1>) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "EventWorkerEnrolledV1DataQueues",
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

impl TryFrom<Vec<CommonIdV1>> for EventWorkerEnrolledV1DataQueues {
    type Error = ContractError;

    fn try_from(items: Vec<CommonIdV1>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<EventWorkerEnrolledV1DataQueues> for Vec<CommonIdV1> {
    fn from(value: EventWorkerEnrolledV1DataQueues) -> Vec<CommonIdV1> {
        value.0
    }
}

impl Serialize for EventWorkerEnrolledV1DataQueues {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `data.workspace_aliases` in `urn:ads:event:worker.enrolled:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommonWorkdirAliasV1>")]
pub struct EventWorkerEnrolledV1DataWorkspaceAliases(Vec<CommonWorkdirAliasV1>);

impl EventWorkerEnrolledV1DataWorkspaceAliases {
    pub const MAX_ITEMS: usize = 64;

    pub fn new(items: Vec<CommonWorkdirAliasV1>) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "EventWorkerEnrolledV1DataWorkspaceAliases",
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

impl TryFrom<Vec<CommonWorkdirAliasV1>> for EventWorkerEnrolledV1DataWorkspaceAliases {
    type Error = ContractError;

    fn try_from(items: Vec<CommonWorkdirAliasV1>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<EventWorkerEnrolledV1DataWorkspaceAliases> for Vec<CommonWorkdirAliasV1> {
    fn from(value: EventWorkerEnrolledV1DataWorkspaceAliases) -> Vec<CommonWorkdirAliasV1> {
        value.0
    }
}

impl Serialize for EventWorkerEnrolledV1DataWorkspaceAliases {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `data.tools` in `urn:ads:event:worker.enrolled:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommonIdV1>")]
pub struct EventWorkerEnrolledV1DataTools(Vec<CommonIdV1>);

impl EventWorkerEnrolledV1DataTools {
    pub const MAX_ITEMS: usize = 16;

    pub fn new(items: Vec<CommonIdV1>) -> Result<Self, ContractError> {
        if (1..=Self::MAX_ITEMS).contains(&items.len()) && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "EventWorkerEnrolledV1DataTools",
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

impl TryFrom<Vec<CommonIdV1>> for EventWorkerEnrolledV1DataTools {
    type Error = ContractError;

    fn try_from(items: Vec<CommonIdV1>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<EventWorkerEnrolledV1DataTools> for Vec<CommonIdV1> {
    fn from(value: EventWorkerEnrolledV1DataTools) -> Vec<CommonIdV1> {
        value.0
    }
}

impl Serialize for EventWorkerEnrolledV1DataTools {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `data.max_leases` in `urn:ads:event:worker.enrolled:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u16")]
pub struct EventWorkerEnrolledV1DataMaxLeases(u16);

impl EventWorkerEnrolledV1DataMaxLeases {
    pub fn new(value: u16) -> Result<Self, ContractError> {
        if (1..=64).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "EventWorkerEnrolledV1DataMaxLeases",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

impl TryFrom<u16> for EventWorkerEnrolledV1DataMaxLeases {
    type Error = ContractError;

    fn try_from(value: u16) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<EventWorkerEnrolledV1DataMaxLeases> for u16 {
    fn from(value: EventWorkerEnrolledV1DataMaxLeases) -> u16 {
        value.0
    }
}

impl Serialize for EventWorkerEnrolledV1DataMaxLeases {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
