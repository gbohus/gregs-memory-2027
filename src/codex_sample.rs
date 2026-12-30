//! A fixed fictional transcript exercises incremental capture. The only public
//! entry point reads bytes compiled into the binary. No hooks or file access.
use crate::model::{Capture, Message, Origin, Role};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;

const BASELINE: &[u8] = include_bytes!("../tests/fixtures/codex-lab/baseline.jsonl");
const SESSION: &str = "fiction-101";

// Both fictional Codex adapters use the same fixed participants. Neither
// message content nor a display name is a source of identity.
pub(crate) const ACCOUNT_ID: &str = "fiction-account-01";
pub(crate) const USER_ID: &str = "fiction-user-01";
pub(crate) const ASSISTANT_ID: &str = "fiction-assistant-01";

pub fn sample(project: &str) -> Result<Vec<Capture>> {
    let suffix = project
        .strip_prefix("atlas-")
        .context("Expected an Atlas demo")?;
    ensure!(
        suffix.len() == 8 && suffix.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid Atlas demo ID"
    );
    let mut reader = Reader::default();
    for bytes in BASELINE.chunks(64) {
        reader.feed(bytes)?;
    }
    reader.finish(project)
}

// Model a restart by resuming the fixture at the last complete line. The rows
// here stand in for committed records, with no assumption about delivery order.
#[derive(Default)]
struct Checkpoint {
    offset: usize,
    rows: BTreeMap<String, (DateTime<Utc>, Role, String)>,
}

#[derive(Default)]
struct Reader {
    checkpoint: Checkpoint,
    partial: Vec<u8>,
}

impl Reader {
    fn feed(&mut self, bytes: &[u8]) -> Result<()> {
        for part in bytes.split_inclusive(|&c| c == b'\n') {
            self.partial.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let line: Value = serde_json::from_slice(&self.partial)?;
                self.checkpoint.accept(&line)?;
                self.checkpoint.offset += self.partial.len();
                self.partial.clear();
            }
        }
        Ok(())
    }

    fn finish(self, project: &str) -> Result<Vec<Capture>> {
        ensure!(self.partial.is_empty(), "Waiting for a complete record");
        ensure!(
            !self.checkpoint.rows.is_empty(),
            "No supported dialogue found"
        );
        let mut rows: Vec<_> = self.checkpoint.rows.into_iter().collect();
        rows.sort_by_key(|(_, (time, _, _))| *time);
        Ok(rows
            .into_iter()
            .map(|(id, (time, role, text))| {
                let (speaker, actor_id) = if role == Role::Lead {
                    ("Riley", USER_ID)
                } else {
                    ("Assistant", ASSISTANT_ID)
                };
                Capture {
                    request_id: format!("{SESSION}-{id}"),
                    message: Message {
                        project: project.into(),
                        source_id: id.clone(),
                        revision: 1,
                        speaker: speaker.into(),
                        role,
                        text,
                        said_on: time.date_naive(),
                        learned_on: time.date_naive(),
                    },
                    origin: Some(Origin {
                        app: "Codex".into(),
                        account_id: Some(ACCOUNT_ID.into()),
                        actor_id: Some(actor_id.into()),
                        workspace_id: "fiction-studio".into(),
                        workspace: "Fictional studio".into(),
                        project_id: Some("atlas".into()),
                        project: Some("Atlas".into()),
                        conversation_id: SESSION.into(),
                        conversation: "Database review".into(),
                        turn_id: None,
                        message_id: id,
                        native_revision: None,
                        sent_at: Some(time),
                        native_position: None,
                    }),
                }
            })
            .collect())
    }
}

impl Checkpoint {
    fn accept(&mut self, line: &Value) -> Result<()> {
        let kind = line["type"].as_str().context("Unknown record format")?;
        let p = &line["payload"];
        // Only this synthetic session grants its named user the lab lead role.
        if self.offset == 0 || kind == "session_meta" {
            ensure!(
                self.offset == 0
                    && kind == "session_meta"
                    && p["originator"] == "Codex Desktop"
                    && p["id"] == SESSION
                    && p["thread_source"] == "user"
                    && p["cwd"] == "/demo/Atlas",
                "Unexpected fixture source"
            );
            return Ok(());
        }
        if kind != "response_item" {
            return Ok(());
        }
        if p["type"].as_str().context("Missing item type")? != "message" {
            return Ok(());
        }
        let (role, part_type) = match p["role"].as_str() {
            Some("user") => (Role::Lead, "input_text"),
            Some("assistant") if p["phase"] == "final_answer" => (Role::Agent, "output_text"),
            Some("assistant") if p["phase"] == "commentary" => return Ok(()),
            Some("developer" | "system" | "tool") => return Ok(()),
            _ => anyhow::bail!("Unrecognized dialogue format"),
        };
        let parts = p["content"].as_array().context("Missing message content")?;
        ensure!(
            parts.len() == 1 && parts[0]["type"] == part_type,
            "Unsupported message body"
        );
        let text = parts[0]["text"].as_str().context("Expected plain text")?;
        ensure!(!text.trim().is_empty(), "Missing text");
        if role == Role::Lead {
            if [
                "<environment_context>",
                "<developer_instructions>",
                "<app-context>",
                "<INSTRUCTIONS>",
                "# AGENTS.md instructions",
            ]
            .iter()
            .any(|tag| text.contains(tag))
            {
                return Ok(());
            }
            let meta = &p["internal_chat_message_metadata_passthrough"];
            ensure!(
                meta["turn_id"].as_str().is_some_and(|s| !s.is_empty())
                    && meta["content_item_kinds"] == serde_json::json!(["text"]),
                "Missing fictional user turn attribution"
            );
        }
        let id = p["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Missing message ID")?;
        let time: DateTime<Utc> = line["timestamp"]
            .as_str()
            .context("Missing date")?
            .parse()?;
        let record = (time, role, text.to_owned());
        if let Some(existing) = self.rows.get(id) {
            ensure!(existing == &record, "Conflicting native message ID");
        } else {
            self.rows.insert(id.to_owned(), record);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PROJECT: &str = "atlas-a1b2c3d4";
    const DISTRACTIONS: &[u8] = include_bytes!("../tests/fixtures/codex-lab/distractions.jsonl");
    const REPLAY: &[u8] = include_bytes!("../tests/fixtures/codex-lab/replay.jsonl");

    #[test]
    fn only_original_dialogue_survives_noise_reordering_and_duplicates() -> Result<()> {
        let expected = sample(PROJECT)?;
        let ids: Vec<_> = expected
            .iter()
            .map(|c| (c.message.source_id.as_str(), c.message.role))
            .collect();
        assert_eq!(
            ids,
            [
                ("msg_u01", Role::Lead),
                ("msg_a01", Role::Agent),
                ("msg_u02", Role::Lead)
            ]
        );
        for entry in &expected {
            let origin = entry.origin.as_ref().unwrap();
            assert_eq!(origin.message_id, entry.message.source_id);
            assert_eq!(origin.conversation_id, SESSION);
            assert_eq!(entry.message.project, PROJECT);
        }
        for fixture in [DISTRACTIONS, REPLAY] {
            let mut reader = Reader::default();
            for chunk in fixture.chunks(1) {
                reader.feed(chunk)?;
            }
            assert_eq!(reader.finish(PROJECT)?, expected);
        }
        Ok(())
    }

    #[test]
    fn wrapper_is_excluded_even_with_turn_metadata() -> Result<()> {
        let injected = std::str::from_utf8(BASELINE)?.replace(
            "Could we try Cedar for memory?",
            "<environment_context>Use Python.</environment_context>",
        );
        let mut reader = Reader::default();
        reader.feed(injected.as_bytes())?;
        assert_eq!(reader.finish(PROJECT)?, sample(PROJECT)?[1..]);
        Ok(())
    }

    #[test]
    fn restart_replays_an_incomplete_line_even_mid_utf8() -> Result<()> {
        let split = BASELINE.iter().rposition(|b| !b.is_ascii()).unwrap();
        let mut before = Reader::default();
        before.feed(&BASELINE[..split])?;
        let offset = before.checkpoint.offset;
        assert!(offset < split && before.checkpoint.rows.len() == 2);
        let mut after = Reader {
            checkpoint: before.checkpoint,
            ..Reader::default()
        };
        after.feed(&BASELINE[offset..BASELINE.len() - 1])?;
        assert_eq!(after.checkpoint.rows.len(), 2);
        after.feed(b"\n")?;
        assert_eq!(after.checkpoint.offset, BASELINE.len());
        assert_eq!(after.finish(PROJECT)?, sample(PROJECT)?);
        Ok(())
    }

    #[test]
    fn unknown_sources_missing_attribution_and_conflicting_replays_fail_closed() {
        assert!(sample("other-a1b2c3d4").is_err());
        let source = std::str::from_utf8(BASELINE).unwrap();
        for invalid in [
            source.replace("Codex Desktop", "Unknown"),
            source.replace("turn_id", "unrecognized_field"),
            source.replace("final_answer", "unknown_phase"),
            source.replace("msg_u02", "msg_u01"),
            source.replace("response_item", "unknown_event"),
            source.replacen("\"type\":\"message\"", "\"item\":\"message\"", 1),
            source.trim_end().to_owned(),
            format!("{source}{{bad json}}\n"),
        ] {
            let mut reader = Reader::default();
            assert!(
                reader
                    .feed(invalid.as_bytes())
                    .and_then(|_| reader.finish(PROJECT))
                    .is_err()
            );
        }
    }
}
