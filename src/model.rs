//! The local lab accepts fictional utterances from its operator. A reader cannot assign roles.
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Lead,
    Participant,
    Agent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub project: String,
    pub source_id: String,
    pub revision: i32,
    pub speaker: String,
    pub role: Role,
    pub text: String,
    pub said_on: NaiveDate,
    pub learned_on: NaiveDate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub request_id: String,
    pub message: Message,
    #[serde(default)]
    pub origin: Option<Origin>,
}

/// Native address and labels at capture. A personal conversation may have no project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub app: String,
    /// Source account used for capture. Omit when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Native author identifier. Neither identifier grants access or authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_id: Option<String>,
    pub workspace_id: String,
    pub workspace: String,
    pub project_id: Option<String>,
    pub project: Option<String>,
    pub conversation_id: String,
    pub conversation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub message_id: String,
    /// Opaque source version, separate from the local revision counter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_revision: Option<String>,
    /// Original message time when the source supplies it. A day alone does
    /// not establish the order of conflicting events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at: Option<chrono::DateTime<chrono::Utc>>,
    // Internal only. A branch can be readable without its parent. Never
    // serialize an ancestor ID or accept one from a submitted capture.
    #[serde(skip)]
    pub(crate) native_position: Option<NativePosition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativePosition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited: Option<HistoryBase>,
    pub ordinal: u64,
    pub end_byte_offset: u64,
    pub fork: Option<Fork>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Fork {
    pub parent: uuid::Uuid,
    // The inherited prefix may belong to a grandparent, or be empty.
    pub base: Option<HistoryBase>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HistoryBase {
    pub thread_id: uuid::Uuid,
    pub end_ordinal_exclusive: u64,
    pub end_byte_offset: u64,
}

// A display name identifies a person only in the built-in fictional dialogue.
// Native identities are scoped to the service, account and workspace that
// issued them. Neither a name nor a matching pair of missing IDs is proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Author<'a> {
    Local(&'a str),
    Native {
        app: &'a str,
        account: &'a str,
        actor: &'a str,
        workspace: &'a str,
        project: Option<&'a str>,
    },
}

impl Origin {
    pub(crate) fn author<'a>(
        &'a self,
        project: &str,
        source_id: &str,
        speaker: &'a str,
    ) -> Option<Author<'a>> {
        match (&self.account_id, &self.actor_id) {
            (Some(account), Some(actor)) => Some(Author::Native {
                app: &self.app,
                account,
                actor,
                workspace: &self.workspace_id,
                project: self.project_id.as_deref(),
            }),
            (None, None) if self == &Self::local(project, source_id) => {
                Some(Author::Local(speaker))
            }
            _ => None,
        }
    }

    pub fn local(project: &str, source_id: &str) -> Self {
        Self {
            app: "Memory lab".into(),
            account_id: None,
            actor_id: None,
            workspace_id: "local".into(),
            workspace: "Fictional workspace".into(),
            project_id: Some(project.into()),
            project: Some(project.into()),
            conversation_id: project.into(),
            conversation: "Scenario dialogue".into(),
            turn_id: None,
            message_id: source_id.into(),
            native_revision: None,
            sent_at: None,
            native_position: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Decision,
    Question,
    Proposal,
    Open,
    Commitment,
    Report,
    Correction,
    Change,
    Resolution,
    Completion,
    Preference,
    Inference,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub key: String,
    pub value: String,
    /// Only an explicitly named predecessor can constrain a replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_value: Option<String>,
    pub kind: Kind,
    /// Date the claim applies to, as stated. Omit if the message date is the best available date.
    #[serde(default)]
    pub effective_on: Option<NaiveDate>,
    #[serde(default)]
    pub reason: Option<String>,
}

impl Claim {
    pub(crate) fn explicit_default(&self) -> bool {
        matches!(self.kind, Kind::Preference | Kind::Resolution)
            && matches!(
                self.key.as_str(),
                "default.language"
                    | "default.language.new_services"
                    | "default.language.new_projects"
            )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    #[serde(flatten)]
    pub message: Message,
    pub claims: Vec<Claim>,
    pub origin: Origin,
    pub references: Vec<Origin>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Confirmed,
    Open,
    Conflict,
    Suggested,
    Reported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Citation {
    pub source_id: String,
    pub revision: i32,
    pub speaker: String,
    pub said_on: NaiveDate,
    pub learned_on: NaiveDate,
    pub kind: Kind,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub key: String,
    pub status: Status,
    pub value: Option<String>,
    pub effective_on: Option<NaiveDate>,
    pub reason: Option<String>,
    pub citations: Vec<Citation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lens {
    #[serde(default)]
    pub as_of: Option<NaiveDate>,
    #[serde(default)]
    pub known_by: Option<NaiveDate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub project: String,
    pub lens: Lens,
    pub pending: usize,
    pub failed: usize,
    /// An incomplete transcript, an unreceived prompt or mismatched deliveries.
    #[serde(default)]
    pub awaiting_transcript: bool,
    /// Some dialogue was intentionally excluded. Absence cannot prove a negative.
    #[serde(default)]
    pub excluded: bool,
    /// A visible earlier choice has ended. Its replacement is unavailable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded_keys: Vec<String>,
    pub summary: Vec<SummaryLine>,
    pub answers: Vec<Answer>,
    pub evidence: Vec<Evidence>,
}

/// A compact, derived view. It is never fed back as new evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryLine {
    pub text: String,
    pub sources: Vec<SourceRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceRef {
    pub source_id: String,
    pub revision: i32,
}

/// Directed relationship within one project and one decision key.
/// One utterance can replace a database choice and leave the language alone.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ClaimLink {
    pub key: String,
    pub from: SourceRef,
    pub to: SourceRef,
    pub reason: LinkReason,
    pub effective_on: NaiveDate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkReason {
    Revision,
    Change,
    Correction,
    Resolution,
}
