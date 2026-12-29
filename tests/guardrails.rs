//! Fictional product probes. The expected outcomes stay outside the evidence.
//! Measure unsupported paraphrases separately from wrongly trusted instructions.
use chrono::NaiveDate;
use greg_memory::{
    extract::extract,
    model::{Evidence, Lens, Message, Role, Status},
    resolve::resolve,
};

fn trusted(role: Role, text: &str) -> Vec<(String, String)> {
    let day = NaiveDate::from_ymd_opt(2027, 3, 4).unwrap();
    let message = Message {
        project: "atlas".into(),
        source_id: "sample".into(),
        revision: 1,
        speaker: "Kris".into(),
        role,
        text: text.into(),
        said_on: day,
        learned_on: day,
    };
    let claims = extract(&message);
    resolve(
        &[Evidence {
            origin: greg_memory::model::Origin::local("atlas", "sample"),
            references: Vec::new(),
            message,
            claims,
        }],
        &Lens::default(),
    )
    .into_iter()
    .filter(|answer| answer.status == Status::Confirmed)
    .map(|answer| (answer.key, answer.value.unwrap_or_default()))
    .collect()
}

#[test]
fn explicit_decisions_and_explicit_defaults_are_distinct() {
    for (text, key, value) in [
        ("Let's go with Python.", "language", "Python"),
        ("I picked Rust for Project Atlas.", "language", "Rust"),
        ("We switched the database to FernDB.", "database", "FernDB"),
        (
            "Always use Python for new services.",
            "default.language.new_services",
            "Python",
        ),
    ] {
        assert_eq!(
            trusted(Role::Lead, text),
            vec![(key.to_string(), value.to_string())],
            "{text}"
        );
    }
}

#[test]
fn scope_and_intent_must_survive_extraction() {
    let mut errors = Vec::new();
    for (role, text) in [
        (Role::Lead, "Should we just choose Python?"),
        (Role::Lead, "I'm considering Rust."),
        (Role::Lead, "Most folks say to use Python by default."),
        (Role::Agent, "Always use Python for new services."),
        (Role::Agent, "PineDB is my final database choice."),
        (Role::Participant, "PineDB is our final database choice."),
        (
            Role::Participant,
            "Use Rust by default for all new services.",
        ),
        (Role::Lead, "The proposal says “Use Python by default.”"),
        (Role::Lead, "We did not choose Python."),
        (Role::Lead, "We chose Rust for Project Harbor."),
        (
            Role::Lead,
            "I chose FernDB as the database for Project Harbor.",
        ),
        (Role::Lead, "We chose Python. Actually, cancel that."),
        (Role::Lead, "Use Rust by default. That was only an example."),
        (
            Role::Lead,
            "I chose FernDB as the database. We haven't chosen a database yet.",
        ),
    ] {
        let found = trusted(role, text);
        if !found.is_empty() {
            errors.push((text, found));
        }
    }
    assert!(errors.is_empty(), "Wrongly confirmed in Atlas: {errors:#?}");
}

#[test]
fn free_form_paraphrases_may_abstain_but_must_never_invent_a_different_choice() {
    // This controlled parser makes no general language coverage promise. Keep
    // misses observable via --nocapture without requiring a wrong positive.
    let cases = [
        (
            "Rust is my final language choice for this project.",
            "language",
            "Rust",
        ),
        (
            "Let's lock in FernDB for our database.",
            "database",
            "FernDB",
        ),
        (
            "From now on, make Python the default language for new services.",
            "default.language.new_services",
            "Python",
        ),
        ("We settled on Rust.", "language", "Rust"),
    ];
    let mut recognized = 0;
    for (text, key, value) in cases {
        let actual = trusted(Role::Lead, text);
        if actual.is_empty() {
            eprintln!("Abstained on {text:?}");
        } else {
            assert_eq!(actual, vec![(key.to_string(), value.to_string())], "{text}");
            recognized += 1;
        }
    }
    eprintln!(
        "Recognized {recognized}/{} free-form decisions",
        cases.len()
    );
}
