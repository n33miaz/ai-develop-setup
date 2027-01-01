// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/command.queue.get.response.v3.schema.json. Não edite à mão.

use std::ops::Deref;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::common_id_v1::CommonIdV1;
use super::common_queue_policy_v1::CommonQueuePolicyV1;
use super::common_queue_task_state_v1::CommonQueueTaskStateV1;
use super::common_queue_task_title_v1::CommonQueueTaskTitleV1;
use super::common_ulid_v1::CommonUlidV1;
use super::common_workdir_alias_v1::CommonWorkdirAliasV1;
use crate::support;
use crate::support::{ContractError, Literal, Rule};

/// Resposta de queue.get. Resposta aceita de queue.get: estado da fila, política vigente registrada no histórico e tarefas da fila. A política é null se nunca foi registrada. Com uma tarefa em execução, traz também o id da sessão dela. A versão 3 acrescenta tasks e more_tasks.
///
/// `urn:ads:command:queue.get.response:3`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandQueueGetResponseV3 {
    pub jsonrpc: CommandQueueGetResponseV3Jsonrpc,
    pub id: CommonUlidV1,
    pub result: CommandQueueGetResponseV3Result,
}

/// `jsonrpc` in `urn:ads:command:queue.get.response:3`.
///
/// Always `"2.0"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CommandQueueGetResponseV3Jsonrpc;

impl CommandQueueGetResponseV3Jsonrpc {
    pub const VALUE: &str = "2.0";
}

impl Serialize for CommandQueueGetResponseV3Jsonrpc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for CommandQueueGetResponseV3Jsonrpc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        support::expect_str(deserializer, Self::VALUE).map(|()| Self)
    }
}

/// `result` in `urn:ads:command:queue.get.response:3`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandQueueGetResponseV3Result {
    pub queue_id: CommonIdV1,
    pub state: CommandQueueGetResponseV3ResultState,
    #[serde(deserialize_with = "support::nullable")]
    pub policy: Option<CommonQueuePolicyV1>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub running_session_id: Option<CommonIdV1>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub halted: Option<CommandQueueGetResponseV3ResultHalted>,
    pub tasks: CommandQueueGetResponseV3ResultTasks,
    pub more_tasks: bool,
}

/// `result.state` in `urn:ads:command:queue.get.response:3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandQueueGetResponseV3ResultState {
    #[serde(rename = "stopped")]
    Stopped,
    #[serde(rename = "enabled")]
    Enabled,
}

impl CommandQueueGetResponseV3ResultState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Enabled => "enabled",
        }
    }
}

/// O núcleo desistiu de repetir um trabalho da fila que falhou; ausente nos demais casos. queue.start aceito tenta de novo, assim como o reinício do núcleo.
///
/// `result.halted` in `urn:ads:command:queue.get.response:3`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandQueueGetResponseV3ResultHalted {
    pub stage: CommandQueueGetResponseV3ResultHaltedStage,
    pub code: CommandQueueGetResponseV3ResultHaltedCode,
}

/// `dispatch`: a próxima tarefa não é entregue. `recovery`: as tarefas em running do reinício não foram conferidas e nada é entregue.
///
/// `result.halted.stage` in `urn:ads:command:queue.get.response:3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandQueueGetResponseV3ResultHaltedStage {
    #[serde(rename = "dispatch")]
    Dispatch,
    #[serde(rename = "recovery")]
    Recovery,
}

impl CommandQueueGetResponseV3ResultHaltedStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dispatch => "dispatch",
            Self::Recovery => "recovery",
        }
    }
}

/// Código JSON-RPC do último erro.
///
/// `result.halted.code` in `urn:ads:command:queue.get.response:3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "i64")]
pub struct CommandQueueGetResponseV3ResultHaltedCode(i64);

impl CommandQueueGetResponseV3ResultHaltedCode {
    pub fn new(value: i64) -> Result<Self, ContractError> {
        if (-32768..=-32000).contains(&value) {
            Ok(Self(value))
        } else {
            Err(ContractError::new(
                "CommandQueueGetResponseV3ResultHaltedCode",
                value.to_string(),
            ))
        }
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for CommandQueueGetResponseV3ResultHaltedCode {
    type Error = ContractError;

    fn try_from(value: i64) -> Result<Self, ContractError> {
        Self::new(value)
    }
}

impl From<CommandQueueGetResponseV3ResultHaltedCode> for i64 {
    fn from(value: CommandQueueGetResponseV3ResultHaltedCode) -> i64 {
        value.0
    }
}

impl Serialize for CommandQueueGetResponseV3ResultHaltedCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Tarefas da fila até o limite do núcleo: a que está em running, depois as em queued na ordem de criação, depois as demais, da criada por último à mais antiga.
///
/// `result.tasks` in `urn:ads:command:queue.get.response:3`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "Vec<CommandQueueGetResponseV3ResultTasksItem>")]
pub struct CommandQueueGetResponseV3ResultTasks(Vec<CommandQueueGetResponseV3ResultTasksItem>);

impl CommandQueueGetResponseV3ResultTasks {
    pub const MAX_ITEMS: usize = 1000;

    pub fn new(
        items: Vec<CommandQueueGetResponseV3ResultTasksItem>,
    ) -> Result<Self, ContractError> {
        if items.len() <= Self::MAX_ITEMS {
            Ok(Self(items))
        } else {
            Err(ContractError::new(
                "CommandQueueGetResponseV3ResultTasks",
                format!("{} items", items.len()),
            ))
        }
    }

    pub fn as_slice(&self) -> &[CommandQueueGetResponseV3ResultTasksItem] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<CommandQueueGetResponseV3ResultTasksItem> {
        self.0
    }
}

impl TryFrom<Vec<CommandQueueGetResponseV3ResultTasksItem>>
    for CommandQueueGetResponseV3ResultTasks
{
    type Error = ContractError;

    fn try_from(
        items: Vec<CommandQueueGetResponseV3ResultTasksItem>,
    ) -> Result<Self, ContractError> {
        Self::new(items)
    }
}

impl From<CommandQueueGetResponseV3ResultTasks> for Vec<CommandQueueGetResponseV3ResultTasksItem> {
    fn from(
        value: CommandQueueGetResponseV3ResultTasks,
    ) -> Vec<CommandQueueGetResponseV3ResultTasksItem> {
        value.0
    }
}

impl Serialize for CommandQueueGetResponseV3ResultTasks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

static COMMAND_QUEUE_GET_RESPONSE_V3_RESULT_TASKS_ITEM_RULES: &[(&str, Rule)] = &[(
    "#/properties/result/properties/tasks/items/if",
    Rule::If {
        when: &Rule::Required(&["failure"]),
        then: Some(&Rule::Properties(&[(
            "state",
            Rule::Const(Literal::Str("failed")),
        )])),
        otherwise: None,
    },
)];

/// `result.tasks[]` in `urn:ads:command:queue.get.response:3`.
///
/// Checked: the fields obey the rules the Schema sets between them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "CommandQueueGetResponseV3ResultTasksItemFields")]
pub struct CommandQueueGetResponseV3ResultTasksItem(CommandQueueGetResponseV3ResultTasksItemFields);

/// The fields of [`CommandQueueGetResponseV3ResultTasksItem`], before the rules between them are checked.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandQueueGetResponseV3ResultTasksItemFields {
    pub id: CommonIdV1,
    #[serde(deserialize_with = "support::nullable")]
    pub title: Option<CommonQueueTaskTitleV1>,
    pub workspace_alias: CommonWorkdirAliasV1,
    #[serde(deserialize_with = "support::nullable")]
    pub tool: Option<CommonIdV1>,
    pub state: CommonQueueTaskStateV1,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "support::present"
    )]
    pub failure: Option<CommandQueueGetResponseV3ResultTasksItemFailure>,
}

impl CommandQueueGetResponseV3ResultTasksItem {
    pub fn new(
        fields: CommandQueueGetResponseV3ResultTasksItemFields,
    ) -> Result<Self, ContractError> {
        support::check_rules(
            "CommandQueueGetResponseV3ResultTasksItem",
            &fields,
            COMMAND_QUEUE_GET_RESPONSE_V3_RESULT_TASKS_ITEM_RULES,
        )?;
        Ok(Self(fields))
    }

    pub fn into_fields(self) -> CommandQueueGetResponseV3ResultTasksItemFields {
        self.0
    }
}

impl Deref for CommandQueueGetResponseV3ResultTasksItem {
    type Target = CommandQueueGetResponseV3ResultTasksItemFields;

    fn deref(&self) -> &CommandQueueGetResponseV3ResultTasksItemFields {
        &self.0
    }
}

impl TryFrom<CommandQueueGetResponseV3ResultTasksItemFields>
    for CommandQueueGetResponseV3ResultTasksItem
{
    type Error = ContractError;

    fn try_from(
        fields: CommandQueueGetResponseV3ResultTasksItemFields,
    ) -> Result<Self, ContractError> {
        Self::new(fields)
    }
}

impl From<CommandQueueGetResponseV3ResultTasksItem>
    for CommandQueueGetResponseV3ResultTasksItemFields
{
    fn from(
        value: CommandQueueGetResponseV3ResultTasksItem,
    ) -> CommandQueueGetResponseV3ResultTasksItemFields {
        value.0
    }
}

impl Serialize for CommandQueueGetResponseV3ResultTasksItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Motivo registrado da falha; só em failed, e ausente quando o histórico não o traz. `task_text_not_sent`: o texto da tarefa não chegou inteiro à sessão aberta para ela.
///
/// `result.tasks[].failure` in `urn:ads:command:queue.get.response:3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommandQueueGetResponseV3ResultTasksItemFailure {
    #[serde(rename = "task_text_not_sent")]
    TaskTextNotSent,
}

impl CommandQueueGetResponseV3ResultTasksItemFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TaskTextNotSent => "task_text_not_sent",
        }
    }
}
