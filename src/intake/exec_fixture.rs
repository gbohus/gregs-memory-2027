//! Native records from the isolated CLI fixture. The harness can emit a
//! "user" message in the very same turn as the real prompt.
use super::{Event, ExecFixture, MAX_EVENT, Part};
use crate::{
    model::{Fork, HistoryBase},
    store::valid_id,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, de::IgnoredAny};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line<T> {
    #[serde(rename = "type")]
    kind: String,
    timestamp: DateTime<Utc>,
    ordinal: Option<u64>,
    metadata: Option<History>,
    payload: T,
}

// Codex emits both a history record and a message. Only the complete
// original can establish a speaker's words, never a duplicate event.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    #[serde(rename = "history_sequence")]
    _history: u64,
    #[serde(rename = "sampled_through_sequence")]
    _through: u64,
    user_input_order: Option<u64>,
    client_authored: bool,
    retained_source: Option<Retained>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained {
    id: Identity,
    complete: bool,
    revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    message_id: String,
    turn_id: String,
    role: String,
}

#[derive(Deserialize)]
struct Header {
    id: String,
    session_id: String,
    originator: String,
    source: String,
    #[serde(default, deserialize_with = "supplied")]
    thread_source: Option<String>,
    model_provider: String,
    cwd: String,
    agent_id: Option<IgnoredAny>,
    multi_agent: Option<IgnoredAny>,
    #[serde(default, deserialize_with = "supplied")]
    multi_agent_version: Option<String>,
    history_mode: Option<String>,
    #[serde(default, deserialize_with = "supplied")]
    forked_from_id: Option<Uuid>,
    #[serde(default, deserialize_with = "supplied")]
    forked_from_ordinal_exclusive: Option<u64>,
    #[serde(default, deserialize_with = "supplied")]
    history_base: Option<HistoryBase>,
}

// Missing routing fields are permitted only in specific native shapes.
// An explicitly null classification or ancestry field is not an omission.
fn supplied<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

// Read only the routing fields of tool results, notifications and context.
#[derive(Deserialize)]
struct Marker {
    id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    role: Option<String>,
    phase: Option<String>,
    turn_id: Option<String>,
    cwd: Option<String>,
    agent_id: Option<IgnoredAny>,
    is_meta: Option<bool>,
    #[serde(rename = "internal_chat_message_metadata_passthrough")]
    meta: Option<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    turn_id: Option<String>,
    content_item_kinds: Option<Vec<String>>,
}

// Decode a candidate again against the exact accepted shape. Even a single
// extra piece, annotation, attachment or unknown field excludes the whole item.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    #[serde(rename = "type")]
    _kind: String,
    #[serde(rename = "role")]
    _role: String,
    #[serde(rename = "phase")]
    _phase: Option<String>,
    id: String,
    status: Option<String>,
    content: [Text; 1],
    #[serde(rename = "internal_chat_message_metadata_passthrough")]
    meta: Metadata,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    #[serde(rename = "type")]
    kind: String,
    text: String,
    annotations: Option<[IgnoredAny; 0]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    #[serde(rename = "turn_id")]
    _turn: String,
    content_item_kinds: [String; 1],
    create_time: Option<f64>,
    content_item_metadata: Option<[Item; 1]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    provenance: Provenance,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Provenance {
    User {},
    Harness { hook: bool },
}

// Codex records a cancellation notice in the user role before the real
// turn_aborted event. It has no retained source and is not a second prompt.
// Do not recognize this by the wrapper text alone.
fn harness_interruption(raw: &[u8], history: Option<&History>) -> bool {
    if raw.len() > MAX_EVENT
        || !history.is_some_and(|h| {
            !h.client_authored && h.user_input_order.is_none() && h.retained_source.is_none()
        })
    {
        return false;
    }
    let Ok(Line { payload: m, .. }) = serde_json::from_slice::<Line<Message>>(raw) else {
        return false;
    };
    let [piece] = m.content;
    m.status.is_none()
        && valid_id(&m.id).is_ok()
        && m.meta.create_time.is_some()
        && matches!(
            m.meta.content_item_metadata,
            Some([Item {
                provenance: Provenance::Harness { hook: false }
            }])
        )
        && piece.kind == "input_text"
        && piece.annotations.is_none()
        && piece.text.trim().starts_with("<turn_aborted>")
        && piece.text.trim().ends_with("</turn_aborted>")
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub(super) cwd: String,
    pub(super) fork: Option<Fork>,
    pub(super) inherited: Option<HistoryBase>,
    // The edit header repeats the original fork's ID and cut, but its
    // byte offset belongs to an earlier file of this same conversation.
    edited_fork: Option<(Uuid, Option<u64>)>,
}
impl Route {
    pub(super) fn matches_fork(&self, expected: Option<Fork>) -> bool {
        match self.edited_fork {
            Some(tag) => {
                expected.is_some_and(|f| (f.parent, f.base.map(|b| b.end_ordinal_exclusive)) == tag)
            }
            None => self.fork == expected,
        }
    }
}

pub(super) fn header(raw: &[u8], session: &str, edited: bool) -> Result<Route> {
    let header: Line<Header> =
        serde_json::from_slice(raw).map_err(|_| anyhow::anyhow!("Invalid Codex fixture header"))?;
    let p = header.payload;
    let id = Uuid::try_parse(session).context("Invalid fixture session")?;
    ensure!(
        raw.len() <= MAX_EVENT
            && header.kind == "session_meta"
            && !id.is_nil()
            && p.id == session
            && p.session_id == session
            && matches!(
                (
                    p.originator.as_str(),
                    p.source.as_str(),
                    p.thread_source.as_deref()
                ),
                ("codex_exec", "exec", Some("user"))
                    | ("memory_steer_fixture", "vscode", Some("user") | None)
            )
            && p.model_provider == "fixture"
            && !p.cwd.is_empty()
            && p.agent_id.is_none()
            && p.multi_agent.is_none()
            && matches!(p.multi_agent_version.as_deref(), None | Some("disabled")),
        "Unexpected Codex fixture source"
    );
    // After a revert Codex uses the same logical session ID. The new file
    // can inherit a prefix of an older physical version of this session.
    // This shape is only valid in an independently selected version file.
    if edited {
        ensure!(
            p.originator == "memory_steer_fixture"
                && p.history_mode.as_deref() == Some("paginated")
                && (p.forked_from_id.is_some() || p.forked_from_ordinal_exclusive.is_none()),
            "Unsupported native edit source"
        );
        match (p.history_base, header.ordinal) {
            (None, Some(0)) => {}
            (Some(base), Some(start))
                if start > 0
                    && !base.thread_id.is_nil()
                    && base.end_byte_offset > 0
                    && base.end_ordinal_exclusive == start => {}
            _ => anyhow::bail!("Inconsistent native edit boundary"),
        }
        return Ok(Route {
            cwd: p.cwd,
            fork: None,
            inherited: p.history_base,
            edited_fork: p
                .forked_from_id
                .map(|parent| (parent, p.forked_from_ordinal_exclusive)),
        });
    }
    // A fork before the first turn names its parent but inherits no rows.
    // An earlier cut in a nested fork can refer directly to a grandparent.
    let fork = match (
        p.forked_from_id,
        p.history_base,
        p.forked_from_ordinal_exclusive,
        header.ordinal,
    ) {
        (None, None, None, None | Some(0)) => None,
        (Some(parent), None, None, Some(0)) => Some(Fork { parent, base: None }),
        (Some(parent), Some(base), Some(cut), Some(start))
            if cut > 0
                && cut == start
                && cut == base.end_ordinal_exclusive
                && base.end_byte_offset > 0
                && !base.thread_id.is_nil()
                && base.thread_id != id =>
        {
            Some(Fork {
                parent,
                base: Some(base),
            })
        }
        _ => anyhow::bail!("Inconsistent Codex fixture ancestry"),
    };
    if let Some(fork) = fork {
        ensure!(
            p.history_mode.as_deref() == Some("paginated")
                && !fork.parent.is_nil()
                && fork.parent != id,
            "Invalid Codex fixture parent"
        );
    }
    Ok(Route {
        cwd: p.cwd,
        fork,
        inherited: None,
        edited_fork: None,
    })
}

pub(super) fn parse(
    raw: &[u8],
    fixture: ExecFixture<'_>,
    first: bool,
    active_turn: &mut Option<String>,
    next_ordinal: Option<&mut u64>,
) -> Result<Event> {
    let invalid = || anyhow::anyhow!("Invalid CLI fixture record");
    if first {
        let route = header(raw, fixture.id, fixture.generation.is_some())?;
        ensure!(
            route.cwd == fixture.cwd
                && route.matches_fork(fixture.fork)
                && route.inherited == fixture.inherited,
            "Unexpected fixture location or ancestry"
        );
        *active_turn = None;
        return Ok(Event::Ignore);
    }
    let line: Line<Marker> = serde_json::from_slice(raw).map_err(|_| invalid())?;
    if let Some(expected) = next_ordinal {
        ensure!(
            line.ordinal == Some(*expected),
            "Unexpected ordinal in inherited prefix"
        );
        *expected = expected
            .checked_add(1)
            .context("Invalid inherited ordinal")?;
    }
    if fixture.fork.is_some() || fixture.generation.is_some() {
        let start = fixture
            .inherited
            .or_else(|| fixture.fork.and_then(|fork| fork.base))
            .map_or(0, |base| base.end_ordinal_exclusive);
        ensure!(
            line.ordinal.is_some_and(|ordinal| ordinal > start),
            "Expected a local Codex branch record"
        );
    }
    let p = line.payload;
    ensure!(line.kind != "session_meta", "Unexpected session change");
    if p.agent_id.is_some() || p.is_meta == Some(true) {
        return Ok(Event::Ignore);
    }
    match (line.kind.as_str(), p.kind.as_deref()) {
        ("turn_context", _) | ("event_msg", Some("task_started" | "turn_started")) => {
            ensure!(
                p.cwd.as_deref().is_none_or(|path| path == fixture.cwd),
                "Unexpected turn source"
            );
            let turn = p.turn_id.context("Missing CLI turn")?;
            valid_id(&turn)?;
            *active_turn = Some(turn);
            return Ok(Event::Ignore);
        }
        (
            "event_msg",
            Some("turn_aborted" | "turn_interrupted" | "task_complete" | "turn_completed"),
        ) => {
            let turn = p
                .turn_id
                .or_else(|| active_turn.clone())
                .context("Missing CLI turn")?;
            valid_id(&turn)?;
            if active_turn.as_ref() == Some(&turn) {
                *active_turn = None;
            }
            return Ok(
                if matches!(p.kind.as_deref(), Some("turn_aborted" | "turn_interrupted")) {
                    Event::Interrupted { turn }
                } else {
                    Event::Ignore
                },
            );
        }
        ("response_item", Some("message")) => {}
        _ => return Ok(Event::Ignore),
    }
    let part = match (p.role.as_deref(), p.phase.as_deref()) {
        (Some("user"), None) => Part::Prompt,
        (Some("assistant"), Some("final_answer")) => Part::Answer,
        _ => return Ok(Event::Ignore),
    };
    let meta = p.meta.context("Missing CLI message metadata")?;
    if part == Part::Prompt
        && meta
            .content_item_kinds
            .as_deref()
            .is_some_and(|k| k == ["environments.environment_context"])
    {
        return Ok(Event::Ignore);
    }
    let turn = meta.turn_id.context("Missing CLI message turn")?;
    valid_id(&turn)?;
    if part == Part::Answer && active_turn.is_none() {
        return Ok(Event::Ignore);
    }
    ensure!(
        active_turn.as_ref() == Some(&turn),
        "Unexpected CLI message turn"
    );
    if part == Part::Prompt
        && meta
            .content_item_kinds
            .as_deref()
            .is_some_and(|k| k == ["generic.turn_aborted"])
        && harness_interruption(raw, line.metadata.as_ref())
    {
        return Ok(Event::Ignore);
    }
    if part == Part::Answer {
        *active_turn = None;
    }
    let Some(source) = line
        .metadata
        .filter(|history| !history.client_authored)
        .and_then(|history| history.retained_source)
    else {
        return Ok(Event::Excluded { turn, part });
    };
    if !source.complete
        || source.id.turn_id != turn
        || Some(&source.id.message_id) != p.id.as_ref()
        || Some(&source.id.role) != p.role.as_ref()
        || [&source.revision, &source.id.message_id]
            .into_iter()
            .any(|id| valid_id(id).is_err() || !super::privacy::permitted(id))
    {
        return Ok(Event::Excluded { turn, part });
    }
    // A verified ID may distinguish a separate, excluded follow-up even
    // when the payload is ineligible (for example, an attachment).
    let excluded = || match part {
        Part::Prompt => Event::ExcludedPrompt {
            turn: turn.clone(),
            native_id: source.id.message_id.clone(),
        },
        Part::Answer => Event::Excluded {
            turn: turn.clone(),
            part,
        },
    };
    let Ok(Line { payload: m, .. }) = serde_json::from_slice::<Line<Message>>(raw) else {
        return Ok(excluded());
    };
    let [piece] = m.content;
    let accepted = match part {
        Part::Prompt => {
            m.status.is_none()
                && m.meta.content_item_kinds == ["user.text"]
                && m.meta.create_time.is_some()
                && m.meta
                    .content_item_metadata
                    .is_some_and(|[item]| matches!(item.provenance, Provenance::User {}))
                && piece.kind == "input_text"
                && piece.annotations.is_none()
        }
        Part::Answer => {
            m.status.as_deref() == Some("completed")
                && m.meta.content_item_kinds == ["unknown"]
                && m.meta.content_item_metadata.is_none()
                && m.meta.create_time.is_none()
                && piece.kind == "output_text"
                && piece.annotations.is_some()
        }
    };
    if !accepted || raw.len() > MAX_EVENT {
        return Ok(excluded());
    }
    if piece.text.trim().is_empty() {
        return Ok(Event::Missing { turn, part });
    }
    Ok(Event::Message {
        turn,
        part,
        text: piece.text,
        native_id: Some(m.id),
        native_revision: Some(source.revision),
        sent_at: Some(line.timestamp),
        ordinal: line.ordinal,
    })
}
