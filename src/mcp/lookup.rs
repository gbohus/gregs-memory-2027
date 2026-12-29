//! Match only material that survived the date, access and preference checks.
//! The resolver has already evaluated the entire permitted scope. A textual
//! match to yesterday's choice must never turn it into today's answer.
use super::{bounded_result, tool_result};
use crate::{
    model::{Evidence, Origin, Snapshot},
    store::valid_id,
};
use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Default)]
pub(super) struct Selection {
    query: Option<String>,
    source_id: Option<String>,
    after_source: Option<String>,
}

impl Selection {
    pub(super) fn parse(args: &mut Map<String, Value>, scoped: bool) -> Option<Self> {
        fn optional_id(value: Option<Value>) -> Option<Option<String>> {
            match value {
                Some(Value::String(id)) if valid_id(&id).is_ok() => Some(Some(id)),
                None => Some(None),
                _ => None,
            }
        }
        let query = match args.remove("query") {
            Some(Value::String(s))
                if s.len() <= 256 && !s.trim().is_empty() && !s.chars().any(char::is_control) =>
            {
                Some(s.to_lowercase())
            }
            None => None,
            _ => return None,
        };
        let source_id = optional_id(args.remove("source_id"))?;
        let after_source = optional_id(args.remove("after_source"))?;
        if (!scoped && (source_id.is_some() || after_source.is_some()))
            || (source_id.is_some() && (query.is_some() || after_source.is_some()))
        {
            return None;
        }
        Some(Self {
            query,
            source_id,
            after_source,
        })
    }

    pub(super) fn select(&self, mut snapshot: Snapshot) -> View {
        let count = snapshot.evidence.len();
        if let Some(q) = &self.query {
            snapshot.evidence.retain(|row| matches(row, q));
        } else if let Some(id) = &self.source_id {
            snapshot.evidence.retain(|row| row.message.source_id == *id);
        }
        View {
            evidence_complete: (count != snapshot.evidence.len()).then_some(false),
            snapshot,
            next_after_source: None,
        }
    }

    pub(super) fn for_personal(&self, snapshot: Snapshot) -> Option<View> {
        let view = self.select(snapshot);
        (self.query.is_none() || !view.snapshot.evidence.is_empty()).then_some(view)
    }

    // A missing match cannot prove absence when the corresponding text may
    // still be in the queue or withheld. Report the gap without listing
    // groups that have no visible match.
    pub(super) fn has_search_gap(&self, snapshots: &[Snapshot]) -> bool {
        self.query.is_some()
            && snapshots
                .iter()
                .any(|s| s.pending != 0 || s.failed != 0 || s.awaiting_transcript || s.excluded)
    }
}

fn matches(row: &Evidence, needle: &str) -> bool {
    let contains = |s: &str| s.to_lowercase().contains(needle);
    let location = |o: &Origin| {
        [
            o.app.as_str(),
            &o.workspace_id,
            &o.workspace,
            &o.conversation_id,
            &o.conversation,
            &o.message_id,
        ]
        .into_iter()
        .chain(
            [
                &o.account_id,
                &o.actor_id,
                &o.project_id,
                &o.project,
                &o.turn_id,
            ]
            .into_iter()
            .filter_map(|s| s.as_deref()),
        )
        .any(contains)
    };
    let m = &row.message;
    contains(&m.text)
        || contains(&m.speaker)
        || contains(&m.source_id)
        || contains(&m.project)
        || location(&row.origin)
        || row.references.iter().any(location)
}

#[derive(Serialize)]
pub(super) struct View {
    #[serde(flatten)]
    pub(super) snapshot: Snapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence_complete: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_after_source: Option<String>,
}

impl View {
    /// Keep the complete decision set and coverage flags on every page. Only
    /// split between original messages, and recheck visibility on every call.
    pub(super) fn page(mut self, selection: &Selection) -> Value {
        let evidence = &mut self.snapshot.evidence;
        if let Some(cursor) = &selection.after_source {
            let Some(index) = evidence
                .iter()
                .position(|e| e.message.source_id == *cursor)
                .filter(|i| i + 1 < evidence.len())
            else {
                return tool_result(
                    "Evidence changed or cursor is invalid. Restart this lookup without after_source.",
                    true,
                );
            };
            evidence.drain(..=index);
            self.evidence_complete = Some(false);
        }
        loop {
            if let Some(result) = bounded_result(&self) {
                return result;
            }
            let evidence = &mut self.snapshot.evidence;
            if evidence.len() <= 1 {
                return tool_result(
                    "The resolved answers or an individual source exceed 128 KiB. No partial answer was returned.",
                    true,
                );
            }
            // Geometric reduction bounds serialization attempts and avoids
            // guessing the encoded size of escaped text or its source links.
            evidence.truncate(evidence.len() / 2);
            self.next_after_source = evidence.last().map(|row| row.message.source_id.clone());
            self.evidence_complete = Some(false);
        }
    }
}
