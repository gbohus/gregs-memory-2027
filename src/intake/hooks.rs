//! Decode a single synthetic Codex event. The caller supplies the trusted
//! session identity. A transcript path in an event never selects a file.
use super::{Event, Part};
use crate::store::valid_id;
use anyhow::{Result, anyhow, bail, ensure};
use serde::{Deserialize, Deserializer};

// Deserialize directly into a struct so duplicated keys cannot silently
// replace a session, a turn or the text. Unknown identity fields, including
// subagent metadata, must not be interpreted as the project lead.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hook {
    hook_event_name: String,
    session_id: String,
    turn_id: String,
    cwd: String,
    #[serde(default, deserialize_with = "provided")]
    prompt: Option<String>,
    #[serde(default, deserialize_with = "provided")]
    last_assistant_message: Option<Option<String>>,
    #[serde(default, deserialize_with = "provided")]
    stop_hook_active: Option<bool>,
    #[serde(rename = "transcript_path")]
    _transcript_path: Option<String>,
    #[serde(rename = "model")]
    _model: Option<String>,
    #[serde(rename = "permission_mode")]
    _permission_mode: Option<String>,
}

// Omission is different from explicit null. Only the Stop message can be
// null. A null field from another event still makes the envelope ambiguous.
fn provided<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    decoder: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(decoder).map(Some)
}

pub(super) fn parse(raw: &[u8], session: &str, cwd: &str) -> Result<Event> {
    ensure!(raw.len() <= 64 * 1024, "Hook input exceeds 64 KiB");
    valid_id(session)?;
    // Serde errors can contain values from the rejected event.
    let hook: Hook =
        serde_json::from_slice(raw).map_err(|_| anyhow!("Invalid Codex hook envelope"))?;
    ensure!(
        !cwd.is_empty() && hook.session_id == session && hook.cwd == cwd,
        "Hook does not match the expected session"
    );
    let turn = hook.turn_id;
    valid_id(&turn)?;
    let (part, text) = match hook.hook_event_name.as_str() {
        "UserPromptSubmit"
            if hook.last_assistant_message.is_none() && hook.stop_hook_active.is_none() =>
        {
            (
                Part::Prompt,
                hook.prompt.ok_or_else(|| anyhow!("Missing prompt"))?,
            )
        }
        "Stop" if hook.prompt.is_none() => {
            // A continued turn may emit several Stop events. Defer uncertain
            // answers to recovery instead of storing an intermediate reply.
            match hook.last_assistant_message.flatten() {
                Some(text) if hook.stop_hook_active != Some(true) && !text.trim().is_empty() => {
                    (Part::Answer, text)
                }
                _ => {
                    return Ok(Event::Missing {
                        turn,
                        part: Part::Answer,
                    });
                }
            }
        }
        "Interrupt"
            if hook.prompt.is_none()
                && hook.last_assistant_message.is_none()
                && hook.stop_hook_active.is_none() =>
        {
            return Ok(Event::Interrupted { turn });
        }
        _ => bail!("Unsupported or ambiguous Codex hook"),
    };
    ensure!(!text.trim().is_empty(), "Empty hook message");
    Ok(Event::Message {
        turn,
        part,
        text,
        native_id: None,
        sent_at: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const SESSION: &str = "fiction-101";
    const CWD: &str = "/demo/Atlas";

    fn envelope(name: &str) -> Value {
        json!({
            "hook_event_name": name, "session_id": SESSION, "cwd": CWD,
            "turn_id":"turn-7", "model":"fictional", "permission_mode":"default",
            "transcript_path":"/fictional/does-not-exist.jsonl"
        })
    }

    fn decode(input: Value) -> Result<Event> {
        parse(&serde_json::to_vec(&input)?, SESSION, CWD)
    }

    #[test]
    fn hooks_preserve_exact_dialogue_without_inventing_native_ids_or_times() -> Result<()> {
        let mut question = envelope("UserPromptSubmit");
        question["prompt"] = json!("  Should we try Cedar?\n");
        assert!(matches!(decode(question)?, Event::Message {
            turn, part: Part::Prompt, text, native_id: None, sent_at: None,
        } if turn == "turn-7" && text == "  Should we try Cedar?\n"));
        let mut reply = envelope("Stop");
        reply["stop_hook_active"] = json!(false);
        reply["last_assistant_message"] = json!("I’d try Cedar.");
        reply["transcript_path"] = Value::Null;
        assert!(matches!(decode(reply)?, Event::Message {
            turn, part: Part::Answer, text, native_id: None, sent_at: None,
        } if turn == "turn-7" && text == "I’d try Cedar."));
        Ok(())
    }

    #[test]
    fn interrupted_missing_and_continued_answers_create_no_dialogue() -> Result<()> {
        assert!(matches!(decode(envelope("Interrupt"))?,
            Event::Interrupted { turn } if turn == "turn-7"));
        let mut reply = envelope("Stop");
        for (active, value) in [
            (false, None),
            (false, Some(Value::Null)),
            (false, Some(json!("  "))),
            (true, Some(json!("An interim reply."))),
        ] {
            reply["stop_hook_active"] = json!(active);
            if let Some(value) = value {
                reply["last_assistant_message"] = value;
            }
            assert!(matches!(decode(reply.clone())?, Event::Missing {
                turn, part: Part::Answer,
            } if turn == "turn-7"));
        }
        Ok(())
    }

    #[test]
    fn rejects_unbound_or_ambiguous_events_without_echoing_the_payload() {
        let mut question = envelope("UserPromptSubmit");
        question["prompt"] = json!("private-fictional-value");
        for (field, value) in [
            ("session_id", json!("fiction-102")),
            ("cwd", json!("/demo/Atlas/")),
            ("turn_id", json!("turn 7")),
            ("hook_event_name", json!("SubagentStop")),
            ("agent_id", json!("child")),
            ("thread_source", json!("subagent")),
            ("sessionId", json!("fiction-101")),
            ("last_assistant_message", json!("An answer")),
            ("last_assistant_message", Value::Null),
            ("stop_hook_active", json!(false)),
            ("stop_hook_active", Value::Null),
            ("prompt", json!(["private-fictional-value"])),
        ] {
            let mut input = question.clone();
            input[field] = value;
            let Some(err) = decode(input).err() else {
                panic!("Accepted {field}")
            };
            assert!(!format!("{err:#}").contains("private-fictional-value"));
        }
        let duplicate = question
            .to_string()
            .replacen('{', r#"{"turn_id":"turn-7","#, 1);
        assert!(parse(duplicate.as_bytes(), SESSION, CWD).is_err());
        let mut huge = question.to_string();
        huge.push_str(&" ".repeat(65536));
        assert!(parse(huge.as_bytes(), SESSION, CWD).is_err());
        assert!(parse(b"{}{}", SESSION, CWD).is_err());
    }
}
