// Gerado por contracts/tools/gen-rust.mjs a partir de contracts/schemas/contract.local-api.server-message.v14.schema.json. Não edite à mão.

use serde::{Deserialize, Serialize};

use super::command_approval_list_response_v4::CommandApprovalListResponseV4;
use super::command_harness_list_response_v2::CommandHarnessListResponseV2;
use super::command_inbox_get_response_v1::CommandInboxGetResponseV1;
use super::command_organize_apply_response_v1::CommandOrganizeApplyResponseV1;
use super::command_organize_plan_response_v1::CommandOrganizePlanResponseV1;
use super::command_queue_configured_response_v1::CommandQueueConfiguredResponseV1;
use super::command_queue_get_response_v3::CommandQueueGetResponseV3;
use super::command_response_v2::CommandResponseV2;
use super::command_usage_get_response_v1::CommandUsageGetResponseV1;
use super::event_envelope_v1::EventEnvelopeV1;

/// Mensagem do núcleo à interface. Mensagens do núcleo à interface pelo WebSocket da API local. A versão 14 acrescenta à :13 a resposta de inbox.get.
///
/// `urn:ads:contract:local-api.server-message:14`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ContractLocalApiServerMessageV14 {
    Response(CommandResponseV2),
    HarnessListResponse(CommandHarnessListResponseV2),
    QueueGetResponse(CommandQueueGetResponseV3),
    QueueConfiguredResponse(CommandQueueConfiguredResponseV1),
    UsageGetResponse(CommandUsageGetResponseV1),
    InboxGetResponse(CommandInboxGetResponseV1),
    ApprovalListResponse(CommandApprovalListResponseV4),
    OrganizePlanResponse(CommandOrganizePlanResponseV1),
    OrganizeApplyResponse(CommandOrganizeApplyResponseV1),
    Envelope(EventEnvelopeV1),
}
