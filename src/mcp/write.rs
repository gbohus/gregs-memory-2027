//! The caller supplies an assistant's words, never its role or a trusted claim.
use super::{snapshot_result, tool_result};
use crate::{
    intake::permits_text,
    model::{Capture, Message, Origin, Role},
    store::{LabError, Store, valid_id},
};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::fmt::Write;

pub(super) const GUIDANCE: &str = concat!(
    " Use write_memory only for a fictional final assistant reply with known message IDs. ",
    "Never write as part of a lookup. Only original user evidence can establish user approval. ",
    "A receipt confirms storage. Processing runs separately. Retry with unchanged IDs and content."
);

pub(super) fn definition(bound: bool) -> Value {
    let id = json!({"type":"string","minLength":1,"maxLength":96,"pattern":"^[a-zA-Z0-9._-]+$"});
    let mut schema = json!({
        "type":"object","additionalProperties":false,
        "required":["conversation_id","message_id","said_on","final_reply"],
        "properties":{
            "conversation_id":id,"message_id":id,
            "said_on":{"type":"string","format":"date","description":"Fictional message date, YYYY-MM-DD."},
            "final_reply":{"type":"string","minLength":1,"maxLength":8000,
                "description":"Exact fictional assistant reply up to 8,000 UTF-8 bytes. Exclude private material, tool output and attachments."}
        }
    });
    if !bound {
        schema["properties"]["project"] = id;
        schema["required"]
            .as_array_mut()
            .unwrap()
            .push(json!("project"));
    }
    json!({
        "name":"write_memory",
        "description":"Save one screened final reply as Assistant evidence. Use the original project, conversation and message IDs on every retry. Intake projects starting with sim- are reserved.",
        "inputSchema":schema,
        "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    conversation_id: String,
    message_id: String,
    said_on: String,
    final_reply: String,
}

fn capture(bound: Option<&str>, mut args: Map<String, Value>) -> Option<Capture> {
    // In a bound session even a null project override must be rejected.
    let project = match bound {
        Some(id) => id.to_owned(),
        None => args.remove("project")?.as_str()?.to_owned(),
    };
    let reply: Reply = serde_json::from_value(Value::Object(args)).ok()?;
    let said_on = reply.said_on.parse::<NaiveDate>().ok()?;
    if reply.said_on.len() != 10
        || reply.said_on != said_on.to_string()
        || [&project, &reply.conversation_id, &reply.message_id]
            .iter()
            .any(|id| valid_id(id).is_err() || !permits_text(id))
        || !permits_text(&reply.final_reply)
    {
        return None;
    }
    // Colons cannot occur in validated IDs. Changing the message or date
    // under an existing address must conflict instead of creating a new source.
    let address = format!("{project}:{}:{}", reply.conversation_id, reply.message_id);
    let mut source_id = String::from("mcp-");
    for byte in Sha256::digest(address) {
        write!(source_id, "{byte:02x}").expect("writing to a string");
    }
    let origin = Origin {
        workspace_id: "fictional-mcp".into(),
        workspace: "Fictional MCP workspace".into(),
        actor_id: Some("assistant".into()),
        conversation: reply.conversation_id.clone(),
        conversation_id: reply.conversation_id,
        ..Origin::local(&project, &reply.message_id)
    };
    Some(Capture {
        request_id: source_id.clone(),
        message: Message {
            project,
            source_id,
            revision: 1,
            speaker: "Assistant".into(),
            role: Role::Agent,
            text: reply.final_reply,
            said_on,
            learned_on: said_on,
        },
        origin: Some(origin),
    })
}

pub(super) async fn record(
    db: &Store,
    bound: Option<&str>,
    args: Map<String, Value>,
) -> Option<Value> {
    let Some(input) = capture(bound, args) else {
        return Some(tool_result(
            "Reply rejected. Check the scope, IDs, date and whole-message screening rules.",
            true,
        ));
    };
    match db.capture(input).await {
        Ok(receipt) => Some(snapshot_result(&receipt)),
        Err(error) => {
            // Never send database diagnostics or rejected fields to a client.
            let reason = match error.downcast_ref::<LabError>()? {
                LabError::Conflict(_) => {
                    "Conflicting delivery. Check the original message before retrying."
                }
                LabError::Invalid(_) => "Invalid lab scope or date. Intake projects are reserved.",
                _ => "This source is unavailable.",
            };
            Some(tool_result(reason, true))
        }
    }
}
