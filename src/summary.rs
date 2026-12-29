//! A small, rebuildable briefing for the fictional lab. The extractor accepts
//! source messages only. A generated summary cannot confirm its own claims.
use crate::model::{Answer, Kind, SourceRef, Status, SummaryLine};
use std::collections::BTreeSet;

pub fn summarize(answers: &[Answer]) -> Vec<SummaryLine> {
    answers
        .iter()
        .map(|answer| {
            let label = match answer.key.as_str() {
                "default.language" => "Default language",
                "default.language.new_services" => "Default language for new services",
                "default.language.new_projects" => "Default language for new projects",
                "migration.owner" => "Migration owner",
                "migration.deadline" => "Migration deadline",
                "migration.status" => "Migration status",
                "payment_terms" => "Payment terms",
                "database" => "Database",
                "language" => "Language",
                "engine" => "Memory engine",
                "suggestion" => "Suggestion",
                "blocker" => "Blocker",
                _ => "Topic",
            };
            let value = answer.value.as_deref().unwrap_or("multiple accounts");
            let citation = answer.citations.first();
            let speaker = citation.map_or("Source", |c| c.speaker.as_str());
            let mut text = match answer.status {
                Status::Open => format!("{label} remains open."),
                Status::Conflict => {
                    format!("{label} is disputed. Check the accounts before continuing.")
                }
                Status::Reported => {
                    format!("{label} was reported as {value}. Verification is still needed.")
                }
                Status::Suggested if answer.key == "default.language" => format!(
                    "{value} is a possible preference. No standing instruction is established."
                ),
                Status::Suggested if answer.key == "suggestion" => {
                    format!("{speaker} suggested {value}.")
                }
                Status::Suggested => format!("{label} is a suggestion only ({value})."),
                Status::Confirmed => match (answer.key.as_str(), citation.map(|c| c.kind)) {
                    ("migration.owner", Some(Kind::Commitment)) => {
                        format!("{speaker} committed to the migration.")
                    }
                    ("migration.owner", _) => format!("{value} owns the migration."),
                    ("migration.deadline", Some(Kind::Commitment)) => {
                        format!("{speaker} promised to finish by {value}.")
                    }
                    ("migration.deadline", Some(Kind::Correction)) => {
                        format!("{speaker} corrected the original deadline to {value}.")
                    }
                    ("migration.deadline", Some(Kind::Change)) => {
                        format!("{speaker} moved the deadline to {value}.")
                    }
                    ("migration.status", Some(Kind::Completion)) => {
                        format!("{speaker} reported completing the migration.")
                    }
                    (k, _) if k.starts_with("default.language") => {
                        format!("{speaker} set {value} as the {}.", label.to_lowercase())
                    }
                    (_, Some(Kind::Change)) => {
                        format!("{speaker} changed the {} to {value}.", label.to_lowercase())
                    }
                    (_, Some(Kind::Decision)) => {
                        format!("{speaker} chose {value} as the {}.", label.to_lowercase())
                    }
                    _ => format!(
                        "{speaker} confirmed the {} as {value}.",
                        label.to_lowercase()
                    ),
                },
            };
            if answer.status == Status::Confirmed
                && let Some(date) = answer.effective_on
            {
                text.push_str(&format!(" Effective {date}."));
            }
            let sources = answer
                .citations
                .iter()
                .map(|c| SourceRef {
                    source_id: c.source_id.clone(),
                    revision: c.revision,
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            SummaryLine { text, sources }
        })
        .collect()
}
