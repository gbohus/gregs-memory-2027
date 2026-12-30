//! A small English grammar for the local fictional exercises. Unsupported text
//! stays in evidence. No fuzzy dates, model calls or learning from repetition.
//! The operator sets the project. Naming a different project never grants
//! authority in either scope. Authority is checked again at resolution.
//! Names are single tokens, and quoted or conditional messages can lose
//! unrelated clauses. Within this exercise "owns it" and bare deadline
//! corrections refer to the single migration. Do not generalize that assumption
//! to conversations with multiple work items.
use crate::model::{Claim, Evidence, Kind, Message, Role};
use chrono::{Datelike, NaiveDate};
use regex::Regex;
use std::sync::LazyLock;

// Match entire clauses. An unrecognized preamble or suffix may change the
// meaning of an otherwise exact decision. Compile each literal once.
macro_rules! clause {
    ($($expression:literal),+ $(,)?) => {{
        static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(r"(?i)\A(?:", $($expression,)+ r")\z")).expect("valid grammar")
        });
        &*PATTERN
    }};
}

fn date(text: &str, said_on: NaiveDate) -> Option<NaiveDate> {
    if clause!(r"[0-9]{4}-[0-9]{2}-[0-9]{2}").is_match(text) {
        return NaiveDate::parse_from_str(text, "%Y-%m-%d").ok();
    }
    if !clause!(r"[a-z]+ [0-9]{1,2}(?:,? [0-9]{4})?").is_match(text) {
        return None;
    }
    let mut written = text.replace(',', "");
    if written.split_whitespace().count() == 2 {
        written.push_str(&format!(" {}", said_on.year()));
    }
    NaiveDate::parse_from_str(&written, "%B %e %Y")
        .or_else(|_| NaiveDate::parse_from_str(&written, "%b %e %Y"))
        .ok()
}

fn dated(text: &str, said_on: NaiveDate) -> Option<(Option<NaiveDate>, &str)> {
    let Some(c) = clause!(
        r"(today|yesterday|on),? (?:([a-z]+ \d{1,2}(?:, \d{4})?|\d{4}-\d{2}-\d{2}), )?(.+)"
    )
    .captures(text) else {
        return Some((None, text));
    };
    let expected = match c[1].to_ascii_lowercase().as_str() {
        "yesterday" => Some(said_on.pred_opt()?),
        "today" => Some(said_on),
        _ => None,
    };
    let day = if let Some(explicit) = c.get(2) {
        let parsed = date(explicit.as_str(), said_on)?;
        if expected.is_some_and(|d| d != parsed) {
            return None;
        }
        parsed
    } else {
        expected?
    };
    Some((Some(day), c.get(3)?.as_str()))
}

fn topic(label: &str) -> &'static str {
    match label.to_ascii_lowercase().as_str() {
        "database" => "database",
        "language" | "programming language" => "language",
        "memory engine" | "engine" | "memory" => "engine",
        _ => "suggestion",
    }
}

// Bare technology names need a category. Unfamiliar names work with an
// explicit category, e.g. "as the database".
fn technology(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "rust" | "python" | "go" | "ruby" | "java" | "c++" | "typescript" | "javascript" => {
            Some("language")
        }
        "postgres" | "postgresql" | "mysql" | "sqlite" | "mariadb" => Some("database"),
        _ => None,
    }
}

fn interpreted(role: Role, key: &str, kind: Kind) -> Kind {
    use Kind::*;
    match (role, kind) {
        (Role::Lead, _) | (_, Question | Proposal | Inference | Report) => kind,
        (Role::Participant, Commitment | Completion) => kind,
        (Role::Participant, Correction | Change) if key == "migration.deadline" => kind,
        (_, Preference) => Inference,
        (Role::Agent, Decision | Change | Resolution) => Proposal,
        _ => Report,
    }
}

fn same_project(project: &str, name: &str) -> bool {
    // Each disposable demo uses <name>-<eight hex digits>. Strip only the
    // generated suffix for display-name matching, never for storage or access.
    let display = project
        .rsplit_once('-')
        .filter(|(_, nonce)| nonce.len() == 8 && nonce.bytes().all(|c| c.is_ascii_hexdigit()))
        .map_or(project, |(base, _)| base);
    name.eq_ignore_ascii_case(display) || name.eq_ignore_ascii_case(project)
}

fn mentions_another_project(project: &str, text: &str) -> bool {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|\b(?:for|in|of|on|about)\s+)project\s+([\w-]+)").unwrap()
    });
    NAMED
        .captures_iter(text)
        .any(|c| !same_project(project, &c[1]))
}

// An unscoped qualification can change the meaning of another sentence.
// Abstain without revoking an earlier source. Named topics are handled below.
fn disavows_choice(sentence: &str) -> bool {
    clause!(
        r"(?:(?:actually|wait|sorry|but|no),? )?",
        r"(?:(?:that|this|it)(?:'s| is| was) )?",
        r"(?:hold off(?: (?:for now|on (?:that|it)))?|",
        // A named environment or smaller trial cannot set a project decision.
        r"(?:(?:just |only )?(?:for|in|on) (?:the |our )?)?",
        r"(?:dev|development|testing|test|staging|local|sandbox|demo|prototype|pilot)",
        r"(?: environment)?(?: only)?|not (?:for |in )?(?:prod|production)|",
        r"not (?:my|our|a|the) (?:final )?(?:decision|call|choice)|",
        r"(?:here(?:'s| is) )?(?:just |only )?(?:a |my |our )?(?:suggestion|proposal|recommendation)|",
        r"(?:here(?:'s| is) )?what (?:[\w'-]+ ){1,6}(?:said|suggested|proposed|recommended)",
        r"(?:,? not (?:my|our) (?:decision|call|choice))?|",
        r"(?:(?:i(?:'m| am)|we(?:'re| are)) )?(?:still )?(?:undecided|deciding|not ready to decide)|",
        r"(?:i|we) (?:haven't|have not) decided(?: yet)?|nothing (?:is )?final|not approved)"
    ).is_match(sentence)
}

// Match a complete standalone switch. A condition, quotation or second
// sentence could change its meaning. Never infer the old value from context.
fn standalone_switch(text: &str, role: Role) -> Option<Claim> {
    let c = clause!(
        r"(?:actually,? )?(?:(?:please )?use ([\w+#-]+) instead|",
        r"(?:(?:we(?:'re| are)|i(?:'m| am)) (?:switching|moving)|(?:we|i) (?:switched|moved)) ",
        r"from ([\w+#-]+) to ([\w+#-]+))(?: for this project)?[.!]?"
    )
    .captures(text.trim())?;
    let to = c.get(1).or_else(|| c.get(3))?.as_str();
    let key = technology(to)?;
    let from = c.get(2).map(|v| v.as_str());
    if from.is_some_and(|old| technology(old) != Some(key)) {
        return None;
    }
    Some(Claim {
        key: key.into(),
        value: to.into(),
        previous_value: from.map(str::to_owned),
        kind: interpreted(role, key, Kind::Change),
        effective_on: None,
        reason: None,
    })
}

pub fn extract(m: &Message) -> Vec<Claim> {
    extract_with_coverage(m).0
}

/// A recognized fact is useful even if it shares a message with unparsed
/// text. A plan relying on the absence of blockers needs the whole message.
pub(crate) fn covers_blocker_check(e: &Evidence) -> bool {
    if e.claims.is_empty() {
        return false;
    }
    // Match the original project label used by the transcript worker.
    if e.message.project.starts_with("sim-") {
        let mut original = e.message.clone();
        original.project = e.origin.project.clone().unwrap_or_default();
        return extract_with_coverage(&original).1;
    }
    extract_with_coverage(&e.message).1
}

fn extract_with_coverage(m: &Message) -> (Vec<Claim>, bool) {
    // Splitting a quote first could turn an embedded second sentence into a
    // new instruction by the person quoting it. Abstain on the entire passage.
    let normalized = m.text.replace('’', "'");
    if let Some(change) = standalone_switch(&normalized, m.role) {
        return (vec![change], true);
    }
    // A leading “scratch that” has no target of its own. A separately
    // expressed change or reopening can still specify an exact subject.
    let restatement =
        clause!(r"(?s)(?:actually,? )?scratch that[.,!]\s+(.+)").captures(normalized.trim());
    let mut needs_subject = restatement.is_some();
    let normalized = restatement.as_ref().map_or(normalized.as_str(), |c| &c[1]);
    if normalized.contains(['"', '“', '”', '‘', '\u{60}', '>'])
        || clause!(r"(?s).*(?:^'|[^a-z]'|'[^a-z]|'$).*").is_match(normalized)
        || mentions_another_project(&m.project, normalized)
        || clause!(r"(?s).*\b(?:if|unless|suppose|imagine|hypothetically|pretend|example|",
            r"cancel|disregard|ignore|retract|scratch that|never mind|just kidding|just a proposal)\b.*")
            .is_match(normalized)
    {
        return (vec![], false);
    }
    let mut out = Vec::new();
    let mut covered = restatement.is_none();
    for sentence in normalized.split_inclusive(['.', '?', '!']) {
        let sentence = sentence.split_whitespace().collect::<Vec<_>>().join(" ");
        let question = sentence.ends_with('?');
        let text = sentence.trim_end_matches(['.', '?', '!']).trim();
        if disavows_choice(text) {
            return (vec![], false);
        }
        let Some((effective_on, text)) = dated(text, m.said_on) else {
            covered = false;
            continue;
        };
        let (body, reason) = match text.split_once(" because ") {
            Some((body, why)) if !why.is_empty() => (body, Some(why)),
            _ => (text, None),
        };
        let candidates = parse(body, question, m);
        // Reasons are free text. A simple statement that options are being
        // compared is understood context, without adding a new choice.
        covered &= reason.is_none()
            && (!candidates.is_empty()
                || text.is_empty()
                || clause!(
                    r"(?:i(?:'m| am)|we(?:'re| are)) (?:still )?(?:comparing|evaluating) ",
                    r"(?:databases|languages|(?:memory )?engines)"
                )
                .is_match(text));
        for (key, value, kind) in candidates {
            if needs_subject && !matches!(kind, Kind::Change | Kind::Open | Kind::Resolution) {
                continue;
            }
            needs_subject = false;
            out.push(Claim {
                key: key.into(),
                value,
                previous_value: None,
                kind: interpreted(m.role, key, kind),
                effective_on,
                reason: reason.map(str::to_owned),
            });
        }
    }
    // An explicit denial of a choice in the same message overrides an
    // apparent selection of that same key. Preserve unrelated decisions.
    let disputed: Vec<_> = out
        .iter()
        .filter(|c| c.kind == Kind::Open)
        .map(|c| c.key.clone())
        .collect();
    out.retain(|claim| !disputed.contains(&claim.key) || claim.kind == Kind::Open);
    (out, covered)
}

type Candidate = (&'static str, String, Kind);

fn parse(body: &str, question: bool, m: &Message) -> Vec<Candidate> {
    use Kind::*;
    if let Some(c) = clause!(
        r"(?:((?:can|could|should|shall|might) we (?:use|try|choose))|",
        r"i (?:recommend|suggest|propose)|we (?:could|should) (?:try|use)) ([\w+#-]+)",
        r"(?: (?:as|for) (?:(?:the|our) )?(database|language|memory engine|memory|engine))?"
    )
    .captures(body)
        && valid_name(&c[2])
    {
        // A recommendation with no category cannot fill in an open engine choice.
        let key = c.get(3).map_or("suggestion", |label| topic(label.as_str()));
        let kind = if question || c.get(1).is_some() {
            Question
        } else {
            Proposal
        };
        return vec![(key, c[2].into(), kind)];
    }
    if question {
        return vec![];
    }
    if let Some(c) = clause!(
        r"(?:we|i) (?:haven't|have not) (?:chosen|picked|decided on) ",
        r"(?:a|the|our) (database|language|memory engine|engine)(?: yet)?"
    )
    .captures(body)
    .or_else(|| {
        clause!(
            r"(?:the |our )?(database|language|memory engine|engine) ",
            r"(?:is|remains) (?:still )?(?:undecided|open)"
        )
        .captures(body)
    })
    .or_else(|| {
        clause!(
            r"no (database|language|memory engine|engine) ",
            r"(?:is|has been) (?:approved|chosen|selected)(?: yet)?"
        )
        .captures(body)
    }) {
        return vec![(topic(&c[1]), "open".into(), Open)];
    }
    if let Some(c) = clause!(
        r"(?:i (?:recommend|suggest|propose)|we (?:could|should) (?:try|use)) ",
        r"(net \d+) (?:payment )?terms"
    )
    .captures(body)
    {
        return vec![("payment_terms", c[1].into(), Proposal)];
    }
    if let Some(c) = clause!(
        r"(?:i (?:usually |tend to )?prefer|you (?:seem to |usually )?prefer|",
        r"i'm leaning (?:toward|towards)) ([\w+#-]+)"
    )
    .captures(body)
        && technology(&c[1]) == Some("language")
    {
        return vec![("default.language", c[1].into(), Inference)];
    }
    if let Some(c) = clause!(
        r"(?:(?<reset>from now on),? )?(?:use (?<use>[\w+#-]+) by default|",
        r"always use (?<always>[\w+#-]+)|make (?<language>[\w+#-]+) the default language)",
        r"(?: for (?:all )?new (?<scope>services|projects))?"
    )
    .captures(body)
        && let Some(value) = c.name("use").or(c.name("always")).or(c.name("language"))
        && (technology(value.as_str()) == Some("language")
            || (c.name("language").is_some() && valid_name(value.as_str())))
    {
        let key = match c.name("scope") {
            Some(noun) if noun.as_str().eq_ignore_ascii_case("services") => {
                "default.language.new_services"
            }
            Some(_) => "default.language.new_projects",
            None => "default.language",
        };
        // A lead can explicitly replace this particular standing choice.
        // The same words from an agent remain an inference, never a reset.
        let kind = if m.role == Role::Lead && c.name("reset").is_some() {
            Resolution
        } else {
            Preference
        };
        return vec![(key, value.as_str().into(), kind)];
    }
    if let Some(c) = clause!(
        r"(?:we|i) (?:changed|switched) (?:the|our) ",
        r"(database|language|memory engine|engine) to ([\w+#-]+)(?: today)?"
    )
    .captures(body)
        && valid_name(&c[2])
    {
        return vec![(topic(&c[1]), c[2].into(), Change)];
    }
    // A bare switch needs a recognized category. A plan to migrate is
    // evidence for a new choice, never evidence that migration is complete.
    if let Some(c) = clause!(
        r"(?:actually,? )?(?:(?:we(?:'re| are)|i(?:'m| am)) (?:moving|switching)|",
        r"(?:i|we) (?:switched|moved)) to ([\w+#-]+)(?: for this project)?"
    )
    .captures(body)
        && let Some(key) = technology(&c[1])
    {
        return vec![(key, c[1].into(), Change)];
    }
    if let Some(c) = clause!(
        r"(?:for (?:this project|project [\w-]+), )?(?:the|our) ",
        r"(database|language|programming language) will be ([\w+#-]+)"
    )
    .captures(body)
        && technology(&c[2]) == Some(topic(&c[1]))
    {
        return vec![(topic(&c[1]), c[2].into(), Decision)];
    }
    if let Some(c) = clause!(
        r"(?:(?:ok(?:ay)?(?: cool)?|yes|yep|yeah?),? )?",
        r"(?:(?:i|we) (?:chose|choose|picked|decided (?:to use|on)|settled on|will use)|",
        r"(?:we(?:'re| are)|i(?:'m| am)) (?:going with|settling on)|(?:we|i)'ll use|",
        r"let'?s (?:use|go with|lock in)|(?:please )?use) ([\w+#-]+)(?: and ([\w+#-]+))?",
        r"(?: (?:as|for) (?:the|our) (database|language|programming language|memory engine|engine))?",
        r"(?: for (?:this project|project [\w-]+|([\w-]+)))?",
        // A separate request to record the choice is not a qualification.
        // Other suffixes can limit scope or withdraw approval, so abstain.
        r"(?:, (?:and )?please (?:update|write|edit) (?:the |our )?",
        r"(?:(?:build|project|design|release) )?(?:notes|documentation|docs|changelog))?"
    )
    .captures(body)
    {
        if c.get(4).is_some_and(|name| !same_project(&m.project, name.as_str())) {
            return vec![];
        }
        if let Some(label) = c.get(3) {
            if c.get(2).is_none() && valid_name(&c[1]) {
                return vec![(topic(label.as_str()), c[1].into(), Decision)];
            }
        } else if let Some(key) = technology(&c[1]) {
            let mut decisions = vec![(key, c[1].into(), Decision)];
            if let Some(second) = c.get(2) {
                let Some(other) = technology(second.as_str()) else {
                    return vec![];
                };
                if key == other {
                    return vec![];
                }
                decisions.push((other, second.as_str().into(), Decision));
            }
            return decisions;
        }
    }
    if let Some(c) = clause!(
        r"([\w+#-]+) is (?:my|our) final (language|database|memory engine) choice",
        r"(?: for (?:this project|project [\w-]+))?"
    )
    .captures(body)
        && valid_name(&c[1])
    {
        // A lead's explicit final choice settles an earlier dispute.
        // interpreted() still downgrades other speakers' claims.
        return vec![(topic(&c[2]), c[1].into(), Resolution)];
    }
    if let Some(c) = clause!(r"blocker: (.+)").captures(body) {
        return vec![("blocker", c[1].into(), Report)];
    }
    migration(body, m).unwrap_or_default()
}

fn valid_name(value: &str) -> bool {
    value.chars().next().is_some_and(char::is_alphabetic)
        && !clause!(
            r"a|an|the|none|no|not|never|nothing|it|that|this|nobody|someone|unknown|undecided|",
            r"tbd|neither|either|maybe|if|what|who|i|we|you|they|he|she"
        )
        .is_match(value)
}

fn migration(body: &str, m: &Message) -> Option<Vec<Candidate>> {
    use Kind::*;
    let deadline = |text: &str, kind| -> Option<Candidate> {
        Some((
            "migration.deadline",
            date(text, m.said_on)?.to_string(),
            kind,
        ))
    };
    if let Some(c) =
        clause!(r"i(?:'ll| will) migrate (?:the )?(?:app|application)(?: by (.+))?").captures(body)
    {
        let mut claims = vec![("migration.owner", m.speaker.clone(), Commitment)];
        if let Some(by) = c.get(1) {
            claims.push(deadline(by.as_str(), Commitment)?);
        }
        return Some(claims);
    }
    if let Some(c) = clause!(r"i meant (.+) all along").captures(body) {
        return Some(vec![deadline(&c[1], Correction)?]);
    }
    if let Some(c) = clause!(
        r"(?:we|i) (?:moved|changed|pushed) the (?:migration )?deadline to (.+?)(?: today)?"
    )
    .captures(body)
    {
        return Some(vec![deadline(&c[1], Change)?]);
    }
    if clause!(r"(?:i|we) (?:completed|finished) the migration|the migration is (?:complete|done)")
        .is_match(body)
    {
        return Some(vec![("migration.status", "completed".into(), Completion)]);
    }
    if let Some(c) = clause!(
        r"(?:the migration (?:is|was) handed over to|",
        r"(?:we|i) handed (?:over the migration|the migration over) to|",
        r"(?:we|i) reassigned the migration to) ([\p{L}-]+)"
    )
    .captures(body)
        && valid_name(&c[1])
    {
        return Some(vec![("migration.owner", c[1].into(), Change)]);
    }
    if let Some(c) = clause!(
        r"((?:i|we) confirm (?:that )?)?([\p{L}-]+) (?:still )?owns ",
        r"(?:the migration|it)(?:,? due (.+))?"
    )
    .captures(body)
        && valid_name(&c[2])
    {
        let kind = if c.get(1).is_some() {
            Resolution
        } else {
            Decision
        };
        let mut claims = vec![("migration.owner", c[2].into(), kind)];
        if let Some(due) = c.get(3) {
            claims.push(deadline(due.as_str(), kind)?);
        }
        return Some(claims);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;
    use Role::*;

    fn read(role: Role, text: &str) -> Vec<Claim> {
        extract(&Message {
            project: "beacon-07c0ffee".into(),
            source_id: "trial".into(),
            revision: 1,
            speaker: "Robin".into(),
            role,
            text: text.into(),
            said_on: NaiveDate::from_ymd_opt(2027, 1, 3).unwrap(),
            learned_on: NaiveDate::from_ymd_opt(2028, 2, 7).unwrap(),
        })
    }

    fn check(role: Role, text: &str, wanted: &[(&str, &str, Kind)]) {
        let claims = read(role, text);
        let actual: Vec<_> = claims
            .iter()
            .map(|c| (c.key.as_str(), c.value.as_str(), c.kind))
            .collect();
        assert_eq!(actual, wanted, "{text}");
    }

    #[test]
    fn same_message_can_choose_a_storage_layer_and_leave_the_engine_open() {
        let text = "Today, January 3, I chose BrookDB as the database for Project Beacon. We haven’t chosen a memory engine.";
        check(
            Lead,
            text,
            &[("database", "BrookDB", Decision), ("engine", "open", Open)],
        );
        let claims = read(Lead, text);
        assert_eq!(claims[0].effective_on, NaiveDate::from_ymd_opt(2027, 1, 3));
        assert_eq!(claims[1].effective_on, None);
        assert!(claims.iter().all(|c| c.reason.is_none()));
        check(
            Lead,
            "We changed the database to WillowDB.",
            &[("database", "WillowDB", Change)],
        );
    }

    #[test]
    fn late_decisions_and_explicit_years_use_the_stated_date() {
        let claims = read(
            Lead,
            "Yesterday, January 2, I chose BrookDB as our database because it passed review.",
        );
        assert_eq!(claims[0].effective_on, NaiveDate::from_ymd_opt(2027, 1, 2));
        assert_eq!(claims[0].reason.as_deref(), Some("it passed review"));
        let claims = read(
            Lead,
            "On December 12, 2026, we chose Alder as the memory engine.",
        );
        assert_eq!(
            claims[0].effective_on,
            NaiveDate::from_ymd_opt(2026, 12, 12)
        );
        assert_eq!(claims[0].key, "engine");
        assert_eq!(claims[0].value, "Alder");
        check(
            Lead,
            "We moved the deadline to 2028-02-29.",
            &[("migration.deadline", "2028-02-29", Change)],
        );
    }

    #[test]
    fn preserve_questions_and_unscoped_suggestions_without_inventing_a_choice() {
        check(
            Lead,
            "Could we try Larch for memory? I’m still comparing engines.",
            &[("engine", "Larch", Question)],
        );
        check(
            Agent,
            "I recommend Larch.",
            &[("suggestion", "Larch", Proposal)],
        );
        check(
            Lead,
            "I suggest Spruce as our database.",
            &[("database", "Spruce", Proposal)],
        );
        check(
            Agent,
            "I suggest Net 45 payment terms.",
            &[("payment_terms", "Net 45", Proposal)],
        );
        check(
            Participant,
            "Blocker: Missing approval.",
            &[("blocker", "Missing approval", Report)],
        );
    }

    #[test]
    fn explicit_project_choice_and_standing_default_are_separate() {
        check(
            Lead,
            "Let’s go with Rust and Postgres.",
            &[
                ("language", "Rust", Decision),
                ("database", "Postgres", Decision),
            ],
        );
        check(
            Lead,
            "Use Rust for this project.",
            &[("language", "Rust", Decision)],
        );
        check(
            Lead,
            "Yep, we're going with Go. The database is still undecided.",
            &[("language", "Go", Decision), ("database", "open", Open)],
        );
        check(
            Lead,
            "I prefer Rust.",
            &[("default.language", "Rust", Inference)],
        );
        check(
            Lead,
            "Use Rust by default for all new services.",
            &[("default.language.new_services", "Rust", Preference)],
        );
        check(
            Lead,
            "Always use Python for new services.",
            &[("default.language.new_services", "Python", Preference)],
        );
        check(
            Lead,
            "Make Quartz the default language for new projects.",
            &[("default.language.new_projects", "Quartz", Preference)],
        );
        check(
            Participant,
            "Use Rust by default.",
            &[("default.language", "Rust", Inference)],
        );
        check(
            Agent,
            "Use Rust by default.",
            &[("default.language", "Rust", Inference)],
        );
        check(
            Agent,
            "We chose Rust. We chose Rust.",
            &[
                ("language", "Rust", Proposal),
                ("language", "Rust", Proposal),
            ],
        );
    }

    #[test]
    fn a_commitment_is_not_a_completion() {
        let text = "I’ll migrate the app by January 8 because the current design struggles with concurrent writes.";
        check(
            Participant,
            text,
            &[
                ("migration.owner", "Robin", Commitment),
                ("migration.deadline", "2027-01-08", Commitment),
            ],
        );
        let claims = read(Participant, text);
        assert_eq!(
            claims[1].reason.as_deref(),
            Some("the current design struggles with concurrent writes")
        );
        check(
            Participant,
            "I misspoke. I meant January 11 all along.",
            &[("migration.deadline", "2027-01-11", Correction)],
        );
        check(
            Participant,
            "We moved the deadline to January 11 today.",
            &[("migration.deadline", "2027-01-11", Change)],
        );
        check(
            Participant,
            "I completed the migration.",
            &[("migration.status", "completed", Completion)],
        );
        check(
            Agent,
            "I completed the migration.",
            &[("migration.status", "completed", Report)],
        );
    }

    #[test]
    fn authority_and_intent_survive_owner_disputes() {
        check(
            Lead,
            "Maya owns the migration, due February 1.",
            &[
                ("migration.owner", "Maya", Decision),
                ("migration.deadline", "2027-02-01", Decision),
            ],
        );
        check(
            Lead,
            "The migration is handed over to Jules.",
            &[("migration.owner", "Jules", Change)],
        );
        check(
            Lead,
            "Maya still owns it.",
            &[("migration.owner", "Maya", Decision)],
        );
        check(
            Participant,
            "Maya still owns the migration.",
            &[("migration.owner", "Maya", Report)],
        );
        check(
            Lead,
            "I confirm Jules owns the migration. We moved the deadline to February 12.",
            &[
                ("migration.owner", "Jules", Resolution),
                ("migration.deadline", "2027-02-12", Change),
            ],
        );
    }

    #[test]
    fn ambiguous_or_invalid_text_stays_in_evidence() {
        for text in [
            "See you later!",
            "If approved, use Rust.",
            "Use Rust if tests pass.",
            "Here is my suggestion. We are moving to MySQL.",
            "Actually, use MySQL instead. For staging only.",
            "We switched from Rust to MySQL.",
            "I didn't choose Rust.",
            "I chose Rust?",
            "We chose Rust or Python.",
            "I chose nothing as the database.",
            "Nobody owns the migration.",
            "I’ll migrate the app by February 30.",
            "We moved the deadline to next week.",
            "Today, January 2, I chose Rust.",
            "On February 29, we chose Rust.",
            "An example: “Read this. Always use Rust.”",
            "Assume the trial passes.\nIf so: use Rust.",
            "For example. Use Rust.",
            "Use Rust\nif tests pass.",
            "The following is only a proposed change:\nUse Rust.",
            "I chose Rust because I may change my mind if it fails.",
            "I'll migrate the app by January 8, 23.",
            "'Read this. Use Rust.'",
            "They said: use Rust.",
            "Use Go. Hold off.",
            "Use Go. That's what Sam said, not my decision.",
            "We're going with TypeScript. I'm still undecided.",
            "Yep, use Go for this project?",
            "Here's what Myra Singh suggested. Use JavaScript for this project.",
            "We’re switching to SQLite for dev only.",
            "We’re switching to SQLite. For dev only.",
            "Scratch that, are we moving to PostgreSQL?",
            "Let's use Ruby for another-project, and please update the notes.",
            "Let's use Ruby for Beacon, and please wait for approval.",
            "Ok cool, let's go with Python and SQLite. That's a suggestion.",
            "I haven't completed the migration.",
        ] {
            check(Lead, text, &[]);
        }
    }
}
