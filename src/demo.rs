//! Only fictional utterances go into the queue. The evaluator's answers are separate.
use crate::{
    model::*,
    store::{LabError, Store},
};
use anyhow::Result;
use chrono::NaiveDate;
use serde::Serialize;
use uuid::Uuid;

#[derive(Serialize)]
pub struct Scenario {
    id: &'static str,
    title: &'static str,
    description: &'static str,
}

pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        id: "lantern",
        title: "Project Lantern",
        description: "A lead and an assistant discuss a memory engine and a database.",
    },
    Scenario {
        id: "trace",
        title: "Trace a decision across apps",
        description: "A fictional Codex decision is quoted in Slack. Check the original in Atlas.",
    },
    Scenario {
        id: "correction",
        title: "A corrected promise",
        description: "Brian says he misspoke. Compare both date filters on January 5.",
    },
    Scenario {
        id: "change",
        title: "A changed deadline",
        description: "Brian moves the deadline. Compare January 5 with January 6.",
    },
    Scenario {
        id: "handover",
        title: "A disputed handover",
        description: "Two leads disagree. Check who owned the migration on January 9.",
    },
    Scenario {
        id: "preferences",
        title: "A recurring preference",
        description: "Compare a repeated choice with the lead’s instruction on January 7.",
    },
    Scenario {
        id: "late-report",
        title: "A late report",
        description: "A January 3 decision reaches the project on January 4.",
    },
];

pub async fn create(db: &Store, scenario: &str) -> Result<String> {
    use Role::*;
    if scenario == "trace" {
        let project = format!("atlas-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let originals = crate::codex_sample::sample(&project)?;
        let quote = Origin {
            app: "Slack".into(),
            account_id: None,
            actor_id: None,
            workspace_id: "studio-sandbox".into(),
            workspace: "Fictional studio".into(),
            project_id: None,
            project: None,
            conversation_id: "room-032".into(),
            conversation: "#atlas-migration".into(),
            turn_id: None,
            message_id: "quote-104".into(),
            native_revision: None,
            sent_at: None,
            native_position: None,
        };
        let date = NaiveDate::from_ymd_opt(2027, 1, 4).unwrap();
        db.queue(&originals, Some(("msg_u02", &quote, date)))
            .await?;
        return Ok(project);
    }
    let project = format!("{}-{}", scenario, &Uuid::new_v4().simple().to_string()[..8]);
    let mut inputs = Vec::new();
    let mut add = |id: &str, day: u32, speaker: &str, role: Role, text: &str| {
        let date = NaiveDate::from_ymd_opt(2027, 1, day).expect("valid scenario date");
        inputs.push(Capture {
            origin: None,
            request_id: Uuid::new_v4().to_string(),
            message: Message {
                project: project.clone(),
                source_id: id.into(),
                revision: 1,
                speaker: speaker.into(),
                role,
                text: text.into(),
                said_on: date,
                learned_on: date,
            },
        });
    };
    match scenario {
        "lantern" | "late-report" => {
            add(
                "L1",
                2,
                "Riley",
                Lead,
                "Could we try Cedar for memory? I’m still comparing engines.",
            );
            add("L2", 2, "Assistant", Agent, "I recommend Cedar.");
            if scenario == "lantern" {
                add(
                    "L3",
                    3,
                    "Riley",
                    Lead,
                    "Today, January 3, I chose PostgreSQL as the database for Project Lantern. We haven’t chosen a memory engine.",
                );
            } else {
                add(
                    "L3",
                    4,
                    "Riley",
                    Lead,
                    "Yesterday, January 3, I chose PostgreSQL as the database for this project. We haven’t chosen a memory engine.",
                );
            }
        }
        "correction" | "change" => {
            add(
                "B1",
                4,
                "Brian",
                Participant,
                "I’ll migrate the app by January 8 because the current design struggles with concurrent writes.",
            );
            add(
                "B2",
                6,
                "Brian",
                Participant,
                if scenario == "correction" {
                    "I misspoke. I meant January 11 all along."
                } else {
                    "We moved the deadline to January 11 today."
                },
            );
        }
        "handover" => {
            add(
                "H1",
                2,
                "Robin",
                Lead,
                "Sarah owns the migration, due February 1.",
            );
            add(
                "H1a",
                2,
                "Assistant",
                Agent,
                "I suggest Net 30 payment terms.",
            );
            add(
                "H2",
                7,
                "Robin",
                Lead,
                "The migration is handed over to David.",
            );
            add("H3", 9, "Ellis", Lead, "Sarah still owns the migration.");
            add(
                "H4",
                10,
                "Robin",
                Lead,
                "I confirm David owns the migration. We moved the deadline to February 12.",
            );
        }
        "preferences" => {
            add("P1", 2, "Riley", Lead, "I prefer Rust.");
            add("P2", 3, "Riley", Lead, "I usually prefer Rust.");
            add("P3", 4, "Riley", Lead, "We chose Rust for this project.");
            add(
                "P4",
                5,
                "Assistant",
                Agent,
                "Use Rust by default for all new services.",
            );
            add(
                "P5",
                7,
                "Riley",
                Lead,
                "Use Rust by default for all new services.",
            );
        }
        _ => return Err(LabError::Invalid("Unknown fictional scenario.").into()),
    }
    db.capture_batch(&inputs).await?;
    Ok(project)
}
