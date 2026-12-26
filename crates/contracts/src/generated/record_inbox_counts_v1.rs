// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/record.inbox-counts.v1.schema.json. Não edite à mão.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_id_v1::CommonIdV1;
use super::common_timestamp_v1::CommonTimestampV1;
use crate::support;
use crate::support::ContractError;

/// Contagens da caixa de entrada do dono. Quantos itens abertos a caixa de entrada tem, por urgência e por idade, na data local de quem contou. Só números e nomes de prioridade: o texto, o id e as datas dos itens nunca entram. O gravador da caixa escreve este arquivo e o núcleo só o lê. As contagens de by_priority mais other_priority somam open, e as de by_age também; overdue e due_soon contam itens que já estão numa prioridade.
///
/// `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordInboxCountsV1 {
    pub version: RecordInboxCountsV1Version,
    pub counted_at: CommonTimestampV1,
    pub open: RecordInboxCountsV1Open,
    pub by_priority: RecordInboxCountsV1ByPriority,
    pub other_priority: RecordInboxCountsV1OtherPriority,
    pub overdue: RecordInboxCountsV1Overdue,
    pub due_soon: RecordInboxCountsV1DueSoon,
    pub due_soon_days: RecordInboxCountsV1DueSoonDays,
    pub by_age: RecordInboxCountsV1ByAge,
    pub recent_days: RecordInboxCountsV1RecentDays,
}

/// `version` in `urn:ads:record:inbox-counts:1`.
///
/// Always `1`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct RecordInboxCountsV1Version;

impl RecordInboxCountsV1Version {
    pub const VALUE: i64 = 1;
}

impl Serialize for RecordInboxCountsV1Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for RecordInboxCountsV1Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_i64(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// Total de itens abertos.
///
/// `open` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1Open(u32);

impl RecordInboxCountsV1Open {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1Open",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1Open {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1Open> for u32 {
    fn from(value: RecordInboxCountsV1Open) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1Open {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Uma entrada por prioridade configurada, na ordem de exibição, inclusive as zeradas.
///
/// `by_priority` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<RecordInboxCountsV1ByPriorityItem>")]
pub struct RecordInboxCountsV1ByPriority(Vec<RecordInboxCountsV1ByPriorityItem>);

impl RecordInboxCountsV1ByPriority {
    pub const MAX_ITEMS: usize = 64;

    pub fn new(items: Vec<RecordInboxCountsV1ByPriorityItem>) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS && support::all_distinct(&items) {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1ByPriority",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[RecordInboxCountsV1ByPriorityItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<RecordInboxCountsV1ByPriorityItem> {
        self.0
    }
}

impl TryFrom<Vec<RecordInboxCountsV1ByPriorityItem>> for RecordInboxCountsV1ByPriority {
    type Error = ContractError;

    fn try_from(items: Vec<RecordInboxCountsV1ByPriorityItem>) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<RecordInboxCountsV1ByPriority> for Vec<RecordInboxCountsV1ByPriorityItem> {
    fn from(value: RecordInboxCountsV1ByPriority) -> Vec<RecordInboxCountsV1ByPriorityItem> {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1ByPriority {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `by_priority[]` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordInboxCountsV1ByPriorityItem {
    pub priority: CommonIdV1,
    pub count: RecordInboxCountsV1ByPriorityItemCount,
}

/// `by_priority[].count` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1ByPriorityItemCount(u32);

impl RecordInboxCountsV1ByPriorityItemCount {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1ByPriorityItemCount",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1ByPriorityItemCount {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1ByPriorityItemCount> for u32 {
    fn from(value: RecordInboxCountsV1ByPriorityItemCount) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1ByPriorityItemCount {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Itens com prioridade que saiu da configuração.
///
/// `other_priority` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1OtherPriority(u32);

impl RecordInboxCountsV1OtherPriority {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1OtherPriority",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1OtherPriority {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1OtherPriority> for u32 {
    fn from(value: RecordInboxCountsV1OtherPriority) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1OtherPriority {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Itens com prazo antes da data da contagem.
///
/// `overdue` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1Overdue(u32);

impl RecordInboxCountsV1Overdue {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1Overdue",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1Overdue {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1Overdue> for u32 {
    fn from(value: RecordInboxCountsV1Overdue) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1Overdue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Itens que vencem em até due_soon_days dias, contando o dia da contagem.
///
/// `due_soon` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1DueSoon(u32);

impl RecordInboxCountsV1DueSoon {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1DueSoon",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1DueSoon {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1DueSoon> for u32 {
    fn from(value: RecordInboxCountsV1DueSoon) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1DueSoon {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `due_soon_days` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1DueSoonDays(u32);

impl RecordInboxCountsV1DueSoonDays {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1DueSoonDays",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1DueSoonDays {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1DueSoonDays> for u32 {
    fn from(value: RecordInboxCountsV1DueSoonDays) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1DueSoonDays {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `by_age` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordInboxCountsV1ByAge {
    pub today: RecordInboxCountsV1ByAgeToday,
    pub recent: RecordInboxCountsV1ByAgeRecent,
    pub older: RecordInboxCountsV1ByAgeOlder,
    pub undated: RecordInboxCountsV1ByAgeUndated,
}

/// Criados no dia da contagem.
///
/// `by_age.today` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1ByAgeToday(u32);

impl RecordInboxCountsV1ByAgeToday {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1ByAgeToday",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1ByAgeToday {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1ByAgeToday> for u32 {
    fn from(value: RecordInboxCountsV1ByAgeToday) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1ByAgeToday {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Criados há no máximo recent_days dias, sem o dia da contagem.
///
/// `by_age.recent` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1ByAgeRecent(u32);

impl RecordInboxCountsV1ByAgeRecent {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1ByAgeRecent",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1ByAgeRecent {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1ByAgeRecent> for u32 {
    fn from(value: RecordInboxCountsV1ByAgeRecent) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1ByAgeRecent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Criados há mais de recent_days dias.
///
/// `by_age.older` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1ByAgeOlder(u32);

impl RecordInboxCountsV1ByAgeOlder {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1ByAgeOlder",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1ByAgeOlder {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1ByAgeOlder> for u32 {
    fn from(value: RecordInboxCountsV1ByAgeOlder) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1ByAgeOlder {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Sem data de criação válida.
///
/// `by_age.undated` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1ByAgeUndated(u32);

impl RecordInboxCountsV1ByAgeUndated {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (0..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1ByAgeUndated",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1ByAgeUndated {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1ByAgeUndated> for u32 {
    fn from(value: RecordInboxCountsV1ByAgeUndated) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1ByAgeUndated {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// `recent_days` in `urn:ads:record:inbox-counts:1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "u32")]
pub struct RecordInboxCountsV1RecentDays(u32);

impl RecordInboxCountsV1RecentDays {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if (1..=1000000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "RecordInboxCountsV1RecentDays",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for RecordInboxCountsV1RecentDays {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<RecordInboxCountsV1RecentDays> for u32 {
    fn from(value: RecordInboxCountsV1RecentDays) -> u32 {
        value.0
    }
}

impl Serialize for RecordInboxCountsV1RecentDays {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
