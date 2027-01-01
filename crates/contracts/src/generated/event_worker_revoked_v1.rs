// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/event.worker.revoked.v1.schema.json. Não edite à mão.

use std::num::NonZeroU64;
use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_actor_v1::CommonActorV1;
use super::common_data_class_v1::CommonDataClassV1;
use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use super::common_ulid_v1::CommonUlidV1;
use crate::support;
use crate::support::{ContractError, JsonType, Literal, Rule};

static EVENT_WORKER_REVOKED_V1_RULES: &[(&str, Rule)] = &[(
    "#/allOf/1/properties/actor",
    Rule::Properties(&[(
        "actor",
        Rule::AllOf(&[
            Rule::Type(&[JsonType::Object]),
            Rule::Properties(&[("kind", Rule::Const(Literal::Str("device")))]),
        ]),
    )]),
)];

/// Trabalhador revogado. O dono revogou um trabalhador na máquina principal. É definitivo: o identificador e a chave do aparelho não voltam a ser inscritos.
///
/// `urn:ads:event:worker.revoked:1`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "EventWorkerRevokedV1Fields")]
pub struct EventWorkerRevokedV1(EventWorkerRevokedV1Fields);

/// The fields of [`EventWorkerRevokedV1`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventWorkerRevokedV1Fields {
    pub id: CommonUlidV1,
    pub r#type: EventWorkerRevokedV1Type,
    pub ts: CommonTimestampV1,
    pub stream: EventWorkerRevokedV1Stream,
    pub seq: NonZeroU64,
    pub actor: CommonActorV1,
    #[serde(deserialize_with = "support::nullable")]
    pub cause: Option<CommonUlidV1>,
    pub data_class: CommonDataClassV1,
    pub data: EventWorkerRevokedV1Data,
}

impl EventWorkerRevokedV1 {
    pub fn new(fields: EventWorkerRevokedV1Fields) -> Result<Self, ContractError> {
        support::check_rules(
            "EventWorkerRevokedV1",
            &fields,
            EVENT_WORKER_REVOKED_V1_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> EventWorkerRevokedV1Fields {
        self.0
    }
}

impl Deref for EventWorkerRevokedV1 {
    type Target = EventWorkerRevokedV1Fields;

    fn deref(&self) -> &EventWorkerRevokedV1Fields {
        &self.0
    }
}

impl TryFrom<EventWorkerRevokedV1Fields> for EventWorkerRevokedV1 {
    type Error = ContractError;

    fn try_from(fields: EventWorkerRevokedV1Fields) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<EventWorkerRevokedV1> for EventWorkerRevokedV1Fields {
    fn from(value: EventWorkerRevokedV1) -> EventWorkerRevokedV1Fields {
        value.0
    }
}

impl Serialize for EventWorkerRevokedV1 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `type` in `urn:ads:event:worker.revoked:1`.
///
/// Always `"urn:ads:event:worker.revoked:1"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EventWorkerRevokedV1Type;

impl EventWorkerRevokedV1Type {
    pub const VALUE: &str = "urn:ads:event:worker.revoked:1";
}

impl Serialize for EventWorkerRevokedV1Type {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for EventWorkerRevokedV1Type {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `stream` in `urn:ads:event:worker.revoked:1`.
///
/// Always `"worker/registry"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EventWorkerRevokedV1Stream;

impl EventWorkerRevokedV1Stream {
    pub const VALUE: &str = "worker/registry";
}

impl Serialize for EventWorkerRevokedV1Stream {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for EventWorkerRevokedV1Stream {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `data` in `urn:ads:event:worker.revoked:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventWorkerRevokedV1Data {
    pub device_id: CommonIdV1,
    pub owner_id: CommonIdV1,
    pub via: EventWorkerRevokedV1DataVia,
}

/// `data.via` in `urn:ads:event:worker.revoked:1`.
///
/// Always `"local_ui"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EventWorkerRevokedV1DataVia;

impl EventWorkerRevokedV1DataVia {
    pub const VALUE: &str = "local_ui";
}

impl Serialize for EventWorkerRevokedV1DataVia {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for EventWorkerRevokedV1DataVia {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}
