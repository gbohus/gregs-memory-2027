//! Decode one record from a fictional, chronological Codex transcript.
//! The caller owns the durable cursor and reconciles hook and transcript IDs.
use super::{Event, MAX_EVENT, Part};
use crate::store::valid_id;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, de::IgnoredAny};
use std::collections::BTreeMap;

// Named fields let serde reject duplicate identity, role and turn keys. Ignore
// unneeded payload fields instead of using a tool result or event copy as text.
#[derive(Deserialize)]
struct Record {
    #[serde(rename = "type")]
    kind: String,
    payload: Payload,
    timestamp: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    cwd: Option<String>,
    thread_source: Option<String>,
    originator: Option<String>,
    agent_id: Option<IgnoredAny>,
    is_meta: Option<bool>,
    turn_id: Option<String>,
    role: Option<String>,
    phase: Option<String>,
    content: Option<Content>,
    internal_chat_message_metadata_passthrough: Option<Metadata>,
    #[serde(flatten)]
    other: BTreeMap<String, IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Content {
    Parts(Vec<Piece>),
    Unsupported(IgnoredAny),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Piece {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct Metadata {
    turn_id: Option<String>,
    content_item_kinds: Option<Vec<String>>,
    #[serde(flatten)]
    other: BTreeMap<String, IgnoredAny>,
}

fn wrapper(part: &Piece) -> bool {
    let Some(text) = &part.text else { return false };
    let lower = text.to_ascii_lowercase();
    [
        "<environment_context>",
        "<developer_instructions>",
        "<app-context>",
        "<instructions>",
        "# agents.md instructions",
        "<turn_aborted>",
        "<system-reminder>",
        "<permissions instructions>",
        "<skills_instructions>",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

pub(super) fn parse(
    raw: &[u8],
    session: &str,
    cwd: &str,
    first: bool,
    active_turn: &mut Option<String>,
) -> Result<Event> {
    let Record {
        kind,
        payload: p,
        timestamp,
    } = serde_json::from_slice(raw).map_err(|_| anyhow::anyhow!("Invalid transcript record"))?;
    // A large tool result should not strand the next decision. Decode the
    // complete record inside the snapshot limit before trusting its type.
    let oversized = raw.len() > MAX_EVENT;
    if oversized {
        ensure!(
            !first
                && matches!(
                    (kind.as_str(), p.kind.as_deref()),
                    (
                        "response_item",
                        Some("function_call_output" | "custom_tool_call_output" | "message")
                    ) | ("event_msg", Some("exec_command_end" | "mcp_tool_call_end"))
                ),
            "Transcript record is too large"
        );
    }
    if first {
        valid_id(session)?;
        ensure!(
            kind == "session_meta"
                && p.id.as_deref() == Some(session)
                && !cwd.is_empty()
                && p.cwd.as_deref() == Some(cwd)
                && p.originator.as_deref() == Some("Codex Desktop")
                && p.thread_source.as_deref() == Some("user")
                && p.agent_id.is_none(),
            "Unexpected transcript source"
        );
        *active_turn = None;
        return Ok(Event::Ignore);
    }
    ensure!(kind != "session_meta", "Unexpected session change");
    if p.agent_id.is_some() || p.is_meta == Some(true) {
        return Ok(Event::Ignore);
    }
    if kind == "turn_context"
        || (kind == "event_msg"
            && matches!(p.kind.as_deref(), Some("task_started" | "turn_started")))
    {
        ensure!(
            p.cwd.as_deref().is_none_or(|v| v == cwd),
            "Unexpected turn source"
        );
        if let Some(turn) = &p.turn_id {
            valid_id(turn)?;
        }
        *active_turn = p.turn_id;
        return Ok(Event::Ignore);
    }
    if kind == "event_msg" {
        let interrupted = matches!(p.kind.as_deref(), Some("turn_aborted" | "turn_interrupted"));
        if (interrupted || matches!(p.kind.as_deref(), Some("task_complete" | "turn_completed")))
            && let Some(turn) = p.turn_id.or_else(|| active_turn.clone())
        {
            valid_id(&turn)?;
            if active_turn.as_ref() == Some(&turn) {
                *active_turn = None;
            }
            if interrupted {
                return Ok(Event::Interrupted { turn });
            }
        }
        return Ok(Event::Ignore);
    }
    if kind != "response_item" || p.kind.as_deref() != Some("message") {
        return Ok(Event::Ignore);
    }
    let parts = match &p.content {
        Some(Content::Parts(parts)) => parts.as_slice(),
        _ => &[],
    };
    let meta = p.internal_chat_message_metadata_passthrough.as_ref();
    let metadata_turn = meta.and_then(|m| m.turn_id.as_deref());
    let (turn, part, expected, plain) = match (p.role.as_deref(), p.phase.as_deref()) {
        (Some("user"), None) => {
            // Untagged context belongs to the application. A tagged user
            // message containing that context needs a lasting exclusion.
            if metadata_turn.is_none() && parts.iter().any(wrapper) {
                return Ok(Event::Ignore);
            }
            let turn = metadata_turn.context("Missing user turn")?;
            let plain = meta
                .and_then(|m| m.content_item_kinds.as_deref())
                .is_some_and(|kinds| kinds == ["text"]);
            (turn, Part::Prompt, "input_text", plain)
        }
        (Some("assistant"), Some("final_answer")) => {
            // A bare reply can only belong to a still-open turn. Never revive
            // an interrupted turn to explain a trailing answer or event copy.
            let Some(turn) = p
                .turn_id
                .as_deref()
                .or(metadata_turn)
                .or(active_turn.as_deref())
            else {
                return Ok(Event::Ignore);
            };
            (turn, Part::Answer, "output_text", true)
        }
        _ => return Ok(Event::Ignore),
    };
    valid_id(turn)?;
    ensure!(
        metadata_turn.is_none_or(|t| t == turn) && p.turn_id.as_deref().is_none_or(|t| t == turn),
        "Conflicting message turns"
    );
    if let Some(id) = &p.id {
        valid_id(id)?;
    }
    let turn = turn.to_owned();
    if matches!(part, Part::Prompt) {
        *active_turn = Some(turn.clone());
    } else if active_turn.as_ref() == Some(&turn) {
        *active_turn = None;
    }
    // An unsupported original cannot be filled by a later text-only hook.
    // Unknown message fields may carry attachments outside the text array.
    // Keep true gaps (missing or blank text) distinct so recovery can retry.
    if oversized
        || matches!(p.content, Some(Content::Unsupported(_)))
        || !p.other.is_empty()
        || meta.is_some_and(|m| {
            !m.other.is_empty()
                || m.content_item_kinds
                    .as_ref()
                    .is_some_and(|k| k != &["text"])
        })
        || parts.len() > 1
        || parts
            .iter()
            .any(|piece| !plain || piece.kind.as_deref() != Some(expected) || wrapper(piece))
    {
        return Ok(Event::Excluded { turn, part });
    }
    let text = parts.first().and_then(|body| body.text.as_deref());
    let Some(text) = text.filter(|s| !s.trim().is_empty()) else {
        return Ok(Event::Missing { turn, part });
    };
    Ok(Event::Message {
        turn,
        part,
        text: text.to_owned(),
        native_id: p.id,
        ordinal: None,
        native_revision: None,
        sent_at: timestamp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const BASELINE: &str = include_str!("../../tests/fixtures/codex-lab/baseline.jsonl");
    const NOISE: &str = include_str!("../../tests/fixtures/codex-lab/distractions.jsonl");
    const SESSION: &str = "fiction-101";
    const CWD: &str = "/demo/Atlas";

    fn record(index: usize) -> Value {
        serde_json::from_str(BASELINE.lines().nth(index).unwrap()).unwrap()
    }

    fn next(input: &Value, active: &mut Option<String>) -> Result<Event> {
        parse(&serde_json::to_vec(input)?, SESSION, CWD, false, active)
    }

    #[test]
    fn recovers_only_supported_dialogue_with_original_ids_and_times() -> Result<()> {
        let collect = |fixture: &str| -> Result<Vec<Event>> {
            let mut active = None;
            let mut events = vec![];
            for (n, line) in fixture.lines().enumerate() {
                let event = parse(line.as_bytes(), SESSION, CWD, n == 0, &mut active)?;
                if event != Event::Ignore {
                    events.push(event);
                }
            }
            Ok(events)
        };
        let recovered = collect(BASELINE)?;
        assert_eq!(recovered, collect(NOISE)?);
        assert_eq!(recovered.len(), 3);
        let expected = [
            ("turn-1", Part::Prompt, "msg_u01"),
            ("turn-1", Part::Answer, "msg_a01"),
            ("turn-2", Part::Prompt, "msg_u02"),
        ];
        for (index, (turn, part, id)) in expected.into_iter().enumerate() {
            let original = record(index + 1);
            assert_eq!(
                recovered[index],
                Event::Message {
                    turn: turn.into(),
                    part,
                    text: original["payload"]["content"][0]["text"]
                        .as_str()
                        .unwrap()
                        .into(),
                    native_id: Some(id.into()),
                    ordinal: None,
                    native_revision: None,
                    sent_at: Some(original["timestamp"].as_str().unwrap().parse()?),
                }
            );
        }
        Ok(())
    }

    #[test]
    fn only_an_open_turn_can_explain_an_implicit_final_reply() -> Result<()> {
        let mut active = None;
        let context = json!({"type":"turn_context","payload":{"turn_id":"new","cwd":CWD}});
        let answer = record(2);
        assert_eq!(next(&answer, &mut active)?, Event::Ignore);
        next(&context, &mut active)?;
        let mut late = answer.clone();
        late["payload"]["turn_id"] = json!("old");
        assert!(matches!(next(&late, &mut active)?, Event::Message { turn, .. } if turn=="old"));
        let delayed_abort =
            json!({"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"old"}});
        assert!(
            matches!(next(&delayed_abort, &mut active)?, Event::Interrupted { turn } if turn=="old")
        );
        assert_eq!(active.as_deref(), Some("new"));
        let abort = json!({"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"new"}});
        assert_eq!(
            next(&abort, &mut active)?,
            Event::Interrupted { turn: "new".into() }
        );
        assert_eq!(next(&answer, &mut active)?, Event::Ignore);
        next(&record(1), &mut active)?;
        let done = json!({"type":"event_msg","payload":{"type":"task_complete"}});
        next(&done, &mut active)?;
        assert_eq!(next(&answer, &mut active)?, Event::Ignore);
        let mut tagged = answer;
        tagged["payload"]["internal_chat_message_metadata_passthrough"] =
            json!({"turn_id":"tagged"});
        assert!(
            matches!(next(&tagged, &mut active)?, Event::Message { turn, .. } if turn=="tagged")
        );
        Ok(())
    }

    #[test]
    fn hidden_wrappers_and_progress_do_not_change_attribution() -> Result<()> {
        let mut active = Some("keep".into());
        let mut user = record(1);
        user["payload"]["content"][0]["text"] = json!("<environment_context>fixture");
        user["payload"]["internal_chat_message_metadata_passthrough"] = Value::Null;
        let mut meta = record(3);
        meta["payload"]["is_meta"] = json!(true);
        let mut progress = record(2);
        progress["payload"]["phase"] = json!("commentary");
        for hidden in [user, meta, progress] {
            assert_eq!(next(&hidden, &mut active)?, Event::Ignore);
            assert_eq!(active.as_deref(), Some("keep"));
        }
        let mut reply = record(2);
        reply["payload"]["id"] = Value::Null;
        reply["timestamp"] = Value::Null;
        assert!(matches!(next(&reply, &mut active)?,
            Event::Message { turn, native_id:None, sent_at:None, .. } if turn=="keep"));
        assert_eq!(next(&reply, &mut active)?, Event::Ignore);
        Ok(())
    }

    #[test]
    fn empty_content_is_a_gap_but_malformed_originals_are_excluded() -> Result<()> {
        let mut multipart = record(1);
        multipart["payload"]["content"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"input_image"}));
        let mut wrong_kind = record(1);
        wrong_kind["payload"]["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
            json!(["text", "image"]);
        let mut empty = record(1);
        empty["payload"]["content"][0]["text"] = json!(" ");
        for unsupported in [multipart, wrong_kind] {
            assert_eq!(
                next(&unsupported, &mut None)?,
                Event::Excluded {
                    turn: "turn-1".into(),
                    part: Part::Prompt
                }
            );
        }
        assert_eq!(
            next(&empty, &mut None)?,
            Event::Missing {
                turn: "turn-1".into(),
                part: Part::Prompt
            }
        );
        let duplicate = br#"{"type":"response_item","payload":{"type":"message","role":"assistant",
            "phase":"final_answer","turn_id":"t","content":[{"type":"output_text","text":"a","text":"b"}]}}"#;
        assert_eq!(
            parse(duplicate, SESSION, CWD, false, &mut None)?,
            Event::Excluded {
                turn: "t".into(),
                part: Part::Answer
            }
        );
        Ok(())
    }

    #[test]
    fn mixed_or_malformed_originals_cannot_be_filled_by_later_text_only_hooks() -> Result<()> {
        for (idx, part, kind) in [
            (1, Part::Prompt, "input_text"),
            (2, Part::Answer, "output_text"),
        ] {
            let text = json!({"type":kind,"text":"We chose Rust."});
            for parts in [
                json!([text, null]),
                json!([text, {"type":kind,"text":"password: fictional"}]),
                json!([text, {"image_url":"fictional"}]),
                json!([{"type":kind, "text":"We chose Rust.", "input_file":"fictional"}]),
                json!([{"type":"input_image","image_url":"fictional"}]),
                json!([{"type":kind, "text":"We chose Rust.\n<environment_context>demo"}]),
                json!({"attachments":["fictional"]}),
            ] {
                let mut row = record(idx);
                row["payload"]["content"] = parts.clone();
                let mut active = Some("turn-1".into());
                assert_eq!(
                    next(&row, &mut active)?,
                    Event::Excluded {
                        turn: "turn-1".into(),
                        part
                    },
                    "{parts}"
                );
                assert_eq!(active.is_some(), part == Part::Prompt);
            }
            for where_in_message in ["payload", "metadata"] {
                let mut row = record(idx);
                let fields = if where_in_message == "payload" {
                    &mut row["payload"]
                } else {
                    &mut row["payload"]["internal_chat_message_metadata_passthrough"]
                };
                fields["attachments"] = json!(["fictional"]);
                assert_eq!(
                    next(&row, &mut Some("turn-1".into()))?,
                    Event::Excluded {
                        turn: "turn-1".into(),
                        part
                    }
                );
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_source_changes_without_echoing_input_or_reassigning_turns() -> Result<()> {
        let mut active = Some("prior".into());
        for key in ["id", "cwd", "originator", "thread_source", "agent_id"] {
            let mut header = record(0);
            header["payload"][key] = json!("private marker");
            assert!(
                parse(
                    &serde_json::to_vec(&header)?,
                    SESSION,
                    CWD,
                    true,
                    &mut active
                )
                .is_err()
            );
        }
        let mut no_turn = record(1);
        no_turn["payload"]["internal_chat_message_metadata_passthrough"] = Value::Null;
        let mut conflict = record(1);
        conflict["payload"]["turn_id"] = json!("different");
        let mut invalid = record(2);
        invalid["payload"]["id"] = json!("private marker");
        let mut malformed = record(2);
        malformed["timestamp"] = json!("private marker");
        let switched =
            json!({"type":"turn_context","payload":{"turn_id":"other","cwd":"private marker"}});
        for input in [record(0), no_turn, conflict, invalid, malformed, switched] {
            let err = next(&input, &mut active).unwrap_err();
            assert!(!format!("{err:?}").contains("private marker"));
            assert_eq!(active.as_deref(), Some("prior"));
        }
        Ok(())
    }
}
