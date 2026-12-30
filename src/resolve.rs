//! A deterministic projection of the permitted evidence for one project.
//! The caller supplies only the latest visible revision per source. No answers are cached.
use crate::model::{
    Answer, Author, Citation, Claim, ClaimLink, Evidence, HistoryBase, Kind, Lens, LinkReason,
    Message, Origin, Role, SourceRef, Status,
};
use chrono::{DateTime, NaiveDate, Utc};
use std::collections::BTreeMap;

// A visible source can still explain a past decision after losing authority.
// Apply these limits to candidate answers, never to the historical citations
// supporting a later independent decision.
#[derive(Default)]
pub(crate) struct Endings {
    limits: BTreeMap<String, Vec<(NaiveDate, Limit)>>,
    pub(crate) branches: BTreeMap<uuid::Uuid, HistoryBase>,
}

pub(crate) enum Limit {
    Change(Option<Box<Origin>>),
    ReopenedBy(String, String, Box<Origin>),
    Corrected(String),
    MissingOriginal(String),
}

impl Endings {
    pub(crate) fn add(&mut self, key: String, day: NaiveDate, kind: Limit) {
        self.limits.entry(key).or_default().push((day, kind));
    }

    fn effective(
        &self,
        key: &str,
        date: Option<NaiveDate>,
    ) -> impl Iterator<Item = (NaiveDate, &Limit)> {
        self.limits
            .get(key)
            .into_iter()
            .flatten()
            .filter(move |(day, _)| date.is_none_or(|d| *day <= d))
            .map(|(day, kind)| (*day, kind))
    }

    fn ended(&self, f: &Fact, date: Option<NaiveDate>) -> bool {
        self.effective(&f.claim.key, date)
            .any(|(day, scope)| match scope {
                Limit::Change(origin) => f.precedes(day, origin.as_deref(), self),
                Limit::ReopenedBy(speaker, source, origin) => {
                    f.status == Status::Confirmed
                        && f.message.role == Role::Lead
                        && f.author().is_some_and(|author| {
                            Some(author) == origin.author(&f.message.project, source, speaker)
                        })
                        && f.precedes(day, Some(origin), self)
                }
                Limit::Corrected(source) => f.message.source_id == *source,
                Limit::MissingOriginal(_) => false,
            })
    }

    fn missing_original(&self, f: &Fact) -> bool {
        self.effective(&f.claim.key, None).any(
            |(_, entry)| matches!(entry, Limit::MissingOriginal(id) if f.message.source_id == *id),
        )
    }

    // A lead can name the owner. The lead's own ID tells us nothing about
    // which Robin that is. For native messages, bind a later participant
    // claim to an unambiguous promise by that person. Include that evidence
    // even when a lead's assignment took precedence in the owner answer.
    fn owner_evidence(&self, owners: &[Fact], owner: Answer, f: &Fact) -> Option<Vec<Citation>> {
        if owner.status != Status::Confirmed || owner.value.as_ref() != Some(&f.message.speaker) {
            return None;
        }
        let mut citations = owner.citations;
        let mut matched = false;
        for o in owners.iter().filter(|o| {
            o.status == Status::Confirmed
                && o.claim.kind == Kind::Commitment
                && o.date <= f.date
                && o.message.speaker == f.message.speaker
                && !self.ended(o, Some(f.date))
        }) {
            // A promise and its date in the very same message are one account.
            if o.message != f.message && !o.same_author(f) {
                return None;
            }
            if !matched && !citations.iter().any(|c| c.source_id == o.message.source_id) {
                citations.extend_from_slice(&o.citations);
            }
            matched = true;
        }
        if !matched && !matches!(f.author(), Some(Author::Local(_))) {
            return None;
        }
        Some(citations)
    }

    fn can_commit(&self, owners: &[Fact], f: &Fact) -> bool {
        match answer(owners, Some(f.date), self) {
            Some(a) => self.owner_evidence(owners, a, f).is_some(),
            None => self
                .effective("migration.owner", Some(f.date))
                .next()
                .is_none(),
        }
    }
}

struct Fact<'a> {
    message: &'a Message,
    origin: &'a Origin,
    claim: &'a Claim,
    status: Status,
    date: NaiveDate,
    ordered_at: Option<DateTime<Utc>>,
    reason: Option<&'a str>,
    reset: bool,
    corrected_on: Option<NaiveDate>,
    // Keep a link into this key's history instead of copying the entire
    // provenance chain each time the deadline is corrected.
    prior: Option<usize>,
    // Multiple forks can independently replace one inherited choice.
    replaced_by: Vec<usize>,
    citations: Vec<Citation>,
}

impl<'a> Fact<'a> {
    fn new(item: &'a Evidence, claim: &'a Claim) -> Self {
        let message = &item.message;
        let status = match (message.role, claim.kind, claim.key.as_str()) {
            (Role::Agent, _, _) => Status::Suggested,
            (_, Kind::Question | Kind::Open, _) => Status::Open,
            (Role::Lead, _, _) if claim.explicit_default() => Status::Confirmed,
            (_, _, key) if key.starts_with("default.") => Status::Suggested,
            (_, Kind::Proposal | Kind::Inference | Kind::Preference, _) => Status::Suggested,
            (Role::Lead, Kind::Decision | Kind::Resolution | Kind::Change, _) => Status::Confirmed,
            (_, Kind::Commitment, "migration.owner") if message.speaker == claim.value => {
                Status::Confirmed
            }
            (_, Kind::Commitment, "migration.deadline") => Status::Confirmed,
            (Role::Lead, Kind::Completion, "migration.status") => Status::Confirmed,
            _ => Status::Reported,
        };
        Self {
            message,
            origin: &item.origin,
            claim,
            status,
            date: if claim.kind == Kind::Correction {
                message.said_on
            } else {
                claim.effective_on.unwrap_or(message.said_on)
            },
            ordered_at: None,
            reason: claim.reason.as_deref(),
            reset: matches!(claim.kind, Kind::Resolution | Kind::Change),
            corrected_on: None,
            prior: None,
            replaced_by: Vec::new(),
            citations: vec![Citation {
                source_id: message.source_id.clone(),
                revision: message.revision,
                speaker: message.speaker.clone(),
                said_on: message.said_on,
                learned_on: message.learned_on,
                kind: claim.kind,
                value: claim.value.clone(),
            }],
        }
    }

    fn author(&self) -> Option<Author<'a>> {
        let m = self.message;
        self.origin.author(&m.project, &m.source_id, &m.speaker)
    }

    fn same_author(&self, other: &Fact) -> bool {
        self.author().is_some_and(|a| Some(a) == other.author())
    }

    // A time orders statements in one conversation or an inherited prefix.
    // It cannot date a retroactive decision or identify an unknown author.
    fn can_order_with(&self, other: &Origin, context: &Endings) -> bool {
        let a = self.origin;
        self.message.role == Role::Lead
            && (self.claim.explicit_default()
                || (matches!(self.claim.key.as_str(), "database" | "language" | "engine")
                    && matches!(
                        self.claim.kind,
                        Kind::Decision | Kind::Change | Kind::Resolution | Kind::Open
                    )))
            && self.message.said_on == self.date
            && a.sent_at.is_some_and(|t| t.date_naive() == self.date)
            && other.sent_at.is_some_and(|t| t.date_naive() == self.date)
            && a.app == other.app
            && a.account_id.is_some()
            && a.account_id == other.account_id
            && a.actor_id.is_some()
            && a.actor_id == other.actor_id
            && a.workspace_id == other.workspace_id
            && a.project_id == other.project_id
            && (a.conversation_id == other.conversation_id || inherited(a, other, context))
    }

    fn precedes(&self, day: NaiveDate, later: Option<&Origin>, context: &Endings) -> bool {
        self.date < day
            || (self.date == day
                && later.is_some_and(|origin| {
                    self.can_order_with(origin, context) && self.origin.sent_at < origin.sent_at
                }))
    }

    fn moment(&self) -> (NaiveDate, Option<DateTime<Utc>>) {
        (self.date, self.ordered_at)
    }
}

// A fork inherits only the prefix named in history_base. The immediate
// parent can be different when the user forks at an earlier ancestor.
// A newer timestamp on a sibling branch alone never resolves a conflict.
fn inherited(earlier: &Origin, later: &Origin, context: &Endings) -> bool {
    let Some(first) = earlier.native_position else {
        return false;
    };
    let Some(mut base) = later.native_position.and_then(|p| p.fork?.base) else {
        return false;
    };
    let Ok(id) = uuid::Uuid::try_parse(&earlier.conversation_id) else {
        return false;
    };
    // An edited thread keeps its logical conversation ID. A fork's cut
    // names the exact physical file, whose byte offsets are independent.
    while base.thread_id != first.generation.unwrap_or(id) {
        // Intermediate branches may contain no decision on this subject.
        // Inherited positions strictly decrease, so cycles cannot create order.
        let Some(prior) = context.branches.get(&base.thread_id) else {
            return false;
        };
        if prior.end_ordinal_exclusive >= base.end_ordinal_exclusive {
            return false;
        }
        base = *prior;
    }
    earlier.sent_at < later.sent_at
        && first.ordinal < base.end_ordinal_exclusive
        && first.end_byte_offset <= base.end_byte_offset
}

// Independent chats cannot break a tie by time. Inside a fork, follow only
// the decisions in its own inherited prefix. The most recent explicit switch
// bounds the old evidence, so a chain A -> B -> C does not add an A -> C link.
fn order_choices(facts: &mut [Fact], context: &Endings) {
    let mut days = BTreeMap::new();
    for (i, f) in facts.iter().enumerate() {
        if f.message.role == Role::Lead
            && (f.status == Status::Confirmed || f.claim.kind == Kind::Open)
        {
            days.entry(f.date).or_insert_with(Vec::new).push(i);
        }
    }
    for (_, mut indices) in days {
        let first = &facts[indices[0]];
        if indices.iter().all(|&i| {
            let f = &facts[i];
            first.message.speaker == f.message.speaker
                && first.message.project == f.message.project
                && first.origin.conversation_id == f.origin.conversation_id
                && f.can_order_with(first.origin, context)
        }) {
            for i in indices {
                facts[i].ordered_at = facts[i].origin.sent_at;
            }
            continue;
        }
        if !indices.iter().any(|&i| {
            facts[i]
                .origin
                .native_position
                .is_some_and(|p| p.fork.is_some())
        }) {
            continue;
        }
        indices.sort_by_key(|&i| facts[i].origin.sent_at);
        for (pos, &to) in indices.iter().enumerate() {
            let new = &facts[to];
            if !new.can_order_with(new.origin, context) {
                continue;
            }
            let mut boundary = None;
            for &from in indices[..pos].iter().rev() {
                let old = &facts[from];
                if old.origin.sent_at < boundary {
                    break;
                }
                let new = &facts[to];
                if old.message.project != new.message.project
                    || !old.precedes(new.date, Some(new.origin), context)
                {
                    continue;
                }
                let opening = old.claim.kind == Kind::Open;
                if old.reset || opening {
                    boundary = old.origin.sent_at;
                }
                if opening || new.reset || new.claim.kind == Kind::Open {
                    facts[from].replaced_by.push(to);
                }
            }
        }
    }
}

/// Resolve an implicit reference only against a prior, unambiguous account by the
/// same person in this key. Source IDs break presentation ties, never factual ties.
fn antecedent(history: &[Fact], later: &Fact) -> Option<usize> {
    let message = later.message;
    let mut latest = None;
    for (i, fact) in history.iter().enumerate().rev() {
        if fact.message.said_on >= message.said_on
            || fact.date > message.said_on
            || fact.corrected_on.is_some_and(|d| d < message.said_on)
            || fact.status != Status::Confirmed
            || fact.message.role != message.role
            || !fact.same_author(later)
        {
            continue;
        }
        if let Some((_, day)) = latest {
            if fact.message.said_on < day {
                break;
            }
            // Two distinct sources on one date. There is no way to tell
            // which one the speaker meant to amend.
            return None;
        }
        latest = Some((i, fact.message.said_on));
    }
    latest.map(|(index, _)| index)
}

fn history<'a>(
    mut claims: Vec<(&'a Evidence, &'a Claim)>,
    owners: &[Fact],
    endings: &Endings,
) -> Vec<Fact<'a>> {
    claims.sort_by_key(|(item, c)| {
        let m = &item.message;
        (m.said_on, &m.source_id, m.revision, &c.value)
    });
    // Alternate reference locations do not give a claim another vote.
    claims.dedup_by(|(a, x), (b, y)| a.message == b.message && x == y);
    let mut facts = Vec::with_capacity(claims.len());
    for (item, claim) in claims {
        let message = &item.message;
        let mut fact = Fact::new(item, claim);
        match claim.kind {
            Kind::Commitment
                if claim.key == "migration.deadline" && message.role == Role::Participant =>
            {
                // A promise binds its speaker, never a different assignee.
                if !endings.can_commit(owners, &fact) {
                    fact.status = Status::Reported;
                }
            }
            Kind::Correction
                if fact.status == Status::Reported
                    && (message.role == Role::Lead || claim.key == "migration.deadline") =>
            {
                // Never apply a correction to an inaccessible original or infer a
                // historical date from the correction alone.
                if !endings.missing_original(&fact)
                    && let Some(i) = antecedent(&facts, &fact)
                {
                    let target = &mut facts[i];
                    target.corrected_on = Some(message.said_on);
                    fact.status = Status::Confirmed;
                    fact.date = target.date;
                    fact.reset = target.reset;
                    fact.reason = fact.reason.or(target.reason);
                    fact.prior = Some(i);
                }
            }
            Kind::Change
                if message.role == Role::Participant && claim.key == "migration.deadline" =>
            {
                // A participant can amend their own commitment. A handover or
                // an unresolved dispute blocks them from setting a new deadline.
                if let Some(i) = antecedent(&facts, &fact)
                    && endings.can_commit(owners, &fact)
                {
                    fact.status = Status::Confirmed;
                    fact.prior = Some(i);
                }
            }
            Kind::Completion
                if message.role == Role::Participant && claim.key == "migration.status" =>
            {
                if let Some(owner) = answer(owners, Some(fact.date), endings)
                    && let Some(proof) = endings.owner_evidence(owners, owner, &fact)
                {
                    fact.status = Status::Confirmed;
                    fact.citations.extend(proof);
                }
            }
            _ => {}
        }
        facts.push(fact);
    }
    if facts
        .iter()
        .any(|f| (f.reset || f.claim.kind == Kind::Open) && f.origin.sent_at.is_some())
    {
        order_choices(&mut facts, endings);
    }
    check_predecessors(&mut facts, endings);
    facts
}

// “From A to B” cannot settle a competing choice of C. Compare against the
// active evidence at that point, allowing ordinary aliases. A mismatch stays
// visible as a disagreement and creates no invented replacement edge.
fn check_predecessors(facts: &mut [Fact], endings: &Endings) {
    let mut switches: Vec<_> = facts
        .iter()
        .enumerate()
        .filter(|(_, f)| f.reset && f.claim.previous_value.is_some())
        .map(|(i, f)| (f.date, f.origin.sent_at, i))
        .collect();
    switches.sort_unstable();
    for (_, _, i) in switches {
        let new = &facts[i];
        let Some(from) = &new.claim.previous_value else {
            continue;
        };
        let earlier = |f: &Fact| f.precedes(new.date, Some(new.origin), endings);
        let mut previous: Vec<_> = facts
            .iter()
            .filter(|f| {
                earlier(f)
                    && f.corrected_on.is_none()
                    && !f.replaced_by.iter().any(|&j| earlier(&facts[j]))
                    && !endings.ended(f, Some(new.date))
            })
            .collect();
        retain_active(&mut previous);
        if previous.iter().any(|old| {
            old.status == Status::Confirmed && !same_value(&new.claim.key, &old.claim.value, from)
        }) {
            facts[i].reset = false;
            // This apparent switch may have cut off earlier decisions in
            // an inherited prefix. Let a later resolution see all of them.
            if facts.iter().any(|f| f.replaced_by.contains(&i)) {
                for old in facts.iter_mut() {
                    old.replaced_by.clear();
                }
                order_choices(facts, endings);
            }
        }
    }
}

fn priority(fact: &Fact) -> u8 {
    match fact.status {
        Status::Confirmed if fact.message.role == Role::Lead => 5,
        Status::Confirmed => 4,
        Status::Open if fact.message.role == Role::Lead && fact.claim.kind == Kind::Open => 5,
        Status::Open => 3,
        Status::Reported => 2,
        Status::Suggested => 1,
        Status::Conflict => unreachable!("conflict is a result, never an input"),
    }
}

// Keep each speaker's spelling in their citation. Restrict case folding
// and the one supported alias to technology names, never identities.
fn equivalent(a: &Claim, b: &Claim) -> bool {
    same_value(&a.key, &a.value, &b.value)
}

fn same_value(key: &str, a: &str, b: &str) -> bool {
    let postgres =
        |v: &str| v.eq_ignore_ascii_case("postgres") || v.eq_ignore_ascii_case("postgresql");
    match key {
        "database" if postgres(a) && postgres(b) => true,
        "database"
        | "engine"
        | "language"
        | "default.language"
        | "default.language.new_services"
        | "default.language.new_projects" => a.eq_ignore_ascii_case(b),
        _ => a == b,
    }
}

fn retain_active(current: &mut Vec<&Fact>) {
    // A lead can explicitly reopen their own earlier choice. A question
    // cannot. Another lead's still-live decision remains a disagreement.
    let mut reopened = BTreeMap::new();
    for fact in current.iter() {
        if fact.message.role == Role::Lead
            && fact.claim.kind == Kind::Open
            && let Some(author) = fact.author()
        {
            let last = reopened.entry(author).or_insert(fact.moment());
            *last = (*last).max(fact.moment());
        }
    }
    if !reopened.is_empty() {
        current.retain(|f| {
            f.message.role != Role::Lead
                || f.author()
                    .and_then(|author| reopened.get(&author))
                    .is_none_or(|when| f.moment() >= *when)
        });
        if let Some(when) = current
            .iter()
            .filter(|f| f.status == Status::Confirmed && f.message.role == Role::Lead)
            .map(|f| f.moment())
            .max()
        {
            current.retain(|f| f.claim.kind != Kind::Open || f.moment() >= when);
        }
    }
    if let Some(highest) = current.iter().map(|f| priority(f)).max() {
        current.retain(|f| priority(f) == highest);
    }
    if let Some(start) = current
        .iter()
        .filter(|f| f.status == Status::Confirmed && f.reset)
        .map(|f| f.moment())
        .max()
    {
        current.retain(|f| f.moment() >= start);
    }
}

fn answer(facts: &[Fact], as_of: Option<NaiveDate>, endings: &Endings) -> Option<Answer> {
    let mut current: Vec<_> = facts
        .iter()
        .filter(|f| {
            f.corrected_on.is_none()
                && f.replaced_by.is_empty()
                && as_of.is_none_or(|day| f.date <= day)
                && !endings.ended(f, as_of)
        })
        .collect();
    retain_active(&mut current);
    let first = *current.first()?;
    let unanimous = current.iter().skip(1).all(|f| {
        equivalent(first.claim, f.claim)
            && !(first.claim.key == "migration.owner"
                && first.claim.kind == Kind::Commitment
                && f.claim.kind == Kind::Commitment
                && !first.same_author(f))
    });
    let status = if !unanimous && current.iter().any(|fact| fact.status == Status::Confirmed) {
        Status::Conflict
    } else {
        first.status
    };
    let has_value = unanimous && status != Status::Open;
    let mut reasons = current.iter().filter_map(|f| f.reason);
    let reason = reasons
        .next()
        .filter(|r| has_value && reasons.all(|other| other == *r));
    let mut citations = Vec::new();
    for fact in &current {
        let mut source = Some(*fact);
        while let Some(item) = source {
            citations.extend_from_slice(&item.citations);
            source = item.prior.map(|i| &facts[i]);
        }
    }
    Some(Answer {
        key: first.claim.key.clone(),
        status,
        value: has_value.then(|| first.claim.value.clone()),
        effective_on: current
            .iter()
            .map(|f| f.date)
            .min()
            .filter(|_| status != Status::Conflict),
        reason: reason.map(str::to_owned),
        citations,
    })
}

fn each_history(
    evidence: &[Evidence],
    known_by: Option<NaiveDate>,
    endings: &Endings,
    mut visit: impl FnMut(&[Fact]),
) {
    // Apply the knowledge cutoff before linking corrections to their sources.
    // Apply valid time afterwards, so a later correction can repair an earlier answer.
    let mut grouped = BTreeMap::<&str, Vec<_>>::new();
    for item in evidence {
        if known_by.is_some_and(|day| item.message.learned_on > day) {
            continue;
        }
        for claim in &item.claims {
            grouped.entry(&claim.key).or_default().push((item, claim));
        }
    }
    let owners = history(
        grouped.remove("migration.owner").unwrap_or_default(),
        &[],
        endings,
    );
    visit(&owners);
    for claims in grouped.into_values() {
        visit(&history(claims, &owners, endings));
    }
}

pub fn resolve(evidence: &[Evidence], lens: &Lens) -> Vec<Answer> {
    resolve_visible(evidence, lens, &Endings::default()).0
}

pub(crate) fn resolve_visible(
    evidence: &[Evidence],
    lens: &Lens,
    endings: &Endings,
) -> (Vec<Answer>, Vec<String>) {
    let mut answers = Vec::new();
    let mut withheld = Vec::new();
    each_history(evidence, lens.known_by, endings, |facts| {
        if let Some(a) = answer(facts, lens.as_of, endings) {
            answers.push(a);
        } else if let Some(old) = facts.iter().find(|f| {
            f.status == Status::Confirmed
                && lens.as_of.is_none_or(|d| f.date <= d)
                && endings.ended(f, lens.as_of)
        }) {
            withheld.push(old.claim.key.clone());
        }
    });
    answers.sort_by(|a, b| a.key.cmp(&b.key));
    (answers, withheld)
}

/// Direct replacements across permitted sources. Revisions of one source are
/// handled separately. An ordinary disagreement never supplies a winner.
#[cfg(test)]
fn supersessions(evidence: &[Evidence]) -> Vec<ClaimLink> {
    supersessions_with(evidence, &Endings::default())
}

pub(crate) fn supersessions_with(evidence: &[Evidence], context: &Endings) -> Vec<ClaimLink> {
    let mut links = Vec::new();
    let source = |f: &Fact| SourceRef {
        source_id: f.message.source_id.clone(),
        revision: f.message.revision,
    };
    let mut link = |from: &Fact, to: &Fact, reason| {
        if from.status == Status::Confirmed && from.message.source_id != to.message.source_id {
            links.push(ClaimLink {
                key: to.claim.key.clone(),
                from: source(from),
                to: source(to),
                reason,
                effective_on: to.date,
            });
        }
    };
    each_history(evidence, None, context, |facts| {
        for old in facts {
            for &i in &old.replaced_by {
                let new = &facts[i];
                match new.claim.kind {
                    Kind::Change => link(old, new, LinkReason::Change),
                    Kind::Resolution => link(old, new, LinkReason::Resolution),
                    _ => {}
                }
            }
        }
        // A correction amends exactly its own antecedent. Two competing
        // corrections of that antecedent on one day cannot be ordered.
        let mut corrections = BTreeMap::new();
        for f in facts {
            if f.claim.kind == Kind::Correction
                && let Some(i) = f.prior
            {
                corrections
                    .entry(i)
                    .and_modify(|to| *to = None)
                    .or_insert(Some(f));
            }
        }
        for (i, to) in corrections {
            if let Some(to) = to {
                link(&facts[i], to, LinkReason::Correction);
            }
        }

        let mut timeline: Vec<_> = facts
            .iter()
            .filter(|f| {
                f.corrected_on.is_none()
                    && f.replaced_by.is_empty()
                    && (f.status == Status::Confirmed
                        || (f.message.role == Role::Lead && f.claim.kind == Kind::Open))
            })
            .collect();
        timeline.sort_by_key(|f| f.moment());
        let mut start = 0;
        let mut seen = 0;
        for group in timeline.chunk_by(|a, b| a.moment() == b.moment()) {
            let before = seen;
            seen += group.len();
            if group.iter().any(|f| f.claim.kind == Kind::Open) {
                // Reopening one lead's choice can reveal another's earlier claim.
                start = 0;
                continue;
            }
            if !group.iter().any(|f| f.reset) {
                continue;
            }
            let mut next = timeline[start..seen].to_vec();
            retain_active(&mut next);
            if !next
                .iter()
                .any(|f| f.reset && f.moment() == group[0].moment())
            {
                continue;
            }
            if let [new] = next.as_slice() {
                // A corrected change keeps the original transition, followed
                // by its correction. The next change starts at the repair.
                let mut target = *new;
                while let (Kind::Correction, Some(i)) = (target.claim.kind, target.prior) {
                    target = &facts[i];
                }
                let reason = match target.claim.kind {
                    Kind::Change => LinkReason::Change,
                    Kind::Resolution => LinkReason::Resolution,
                    _ => unreachable!("only changes and resolutions reset a history"),
                };
                let mut previous = timeline[start..before].to_vec();
                retain_active(&mut previous);
                for old in previous {
                    if target.message.role != Role::Participant || old.same_author(target) {
                        link(old, target, reason);
                    }
                }
            }
            // Subsequent changes only replace sources in the current interval.
            start = before;
        }
    });
    links.sort_by(|a, b| (a.effective_on, a).cmp(&(b.effective_on, b)));
    links.dedup();
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2027, 4, d).unwrap()
    }

    fn event(id: &str, d: u32, role: Role, kind: Kind, key: &str, value: &str) -> Evidence {
        Evidence {
            origin: crate::model::Origin::local("Relay", id),
            references: Vec::new(),
            message: Message {
                project: "Relay".into(),
                source_id: id.into(),
                revision: 1,
                speaker: "Ari".into(),
                role,
                text: String::new(),
                said_on: day(d),
                learned_on: day(d),
            },
            claims: vec![Claim {
                key: key.into(),
                value: value.into(),
                previous_value: None,
                kind,
                effective_on: None,
                reason: None,
            }],
        }
    }

    fn at(items: &[Evidence], valid: u32, known: u32) -> Vec<Answer> {
        resolve(
            items,
            &Lens {
                as_of: Some(day(valid)),
                known_by: Some(day(known)),
            },
        )
    }

    #[test]
    fn a_late_decision_can_answer_history_but_was_not_known_then() {
        let mut e = event("choice", 7, Role::Lead, Kind::Decision, "database", "Larch");
        e.claims[0].effective_on = Some(day(3));
        e.message.learned_on = day(8);
        e.message.revision = 3;
        let items = [e];
        assert!(at(&items, 2, 8).is_empty());
        assert!(at(&items, 3, 7).is_empty());
        let decision = &at(&items, 3, 8)[0];
        assert_eq!(decision.status, Status::Confirmed);
        assert_eq!(decision.effective_on, Some(day(3)));
        assert_eq!(decision.reason, None);
        assert_eq!(decision.citations[0].revision, 3);
        assert_eq!(decision.citations[0].said_on, day(7));
        assert_eq!(decision.citations[0].learned_on, day(8));
    }

    #[test]
    fn proposals_do_not_close_questions_or_authorize_standing_rules() {
        let key = "default.language";
        let mut items: Vec<_> = (0..20)
            .map(|n| event(&n.to_string(), 1, Role::Agent, Kind::Preference, key, "Elm"))
            .collect();
        items.push(event("guess", 2, Role::Lead, Kind::Inference, key, "Elm"));
        items.push(event("project", 3, Role::Lead, Kind::Decision, key, "Elm"));
        assert_eq!(at(&items, 4, 4)[0].status, Status::Suggested);
        items.push(event("rule", 5, Role::Lead, Kind::Preference, key, "Swift"));
        items.push(event(
            "idea",
            5,
            Role::Agent,
            Kind::Decision,
            "engine",
            "Maple",
        ));
        items.push(event(
            "query",
            5,
            Role::Lead,
            Kind::Question,
            "engine",
            "Maple",
        ));
        let answers = at(&items, 5, 5);
        assert_eq!(answers[0].status, Status::Confirmed);
        assert_eq!(answers[0].value.as_deref(), Some("Swift"));
        assert_eq!(answers[0].citations.len(), 1);
        assert_eq!(answers[1].status, Status::Open);
        assert_eq!(answers[1].value, None);
    }

    #[test]
    fn spelling_variants_retain_both_accounts_without_creating_a_dispute() {
        let items = [
            event(
                "one",
                1,
                Role::Lead,
                Kind::Decision,
                "database",
                "PostgreSQL",
            ),
            event("two", 2, Role::Lead, Kind::Decision, "database", "postgres"),
        ];
        let decision = &at(&items, 2, 2)[0];
        assert_eq!(decision.status, Status::Confirmed);
        assert_eq!(decision.effective_on, Some(day(1)));
        assert_eq!(decision.citations[0].value, "PostgreSQL");
        assert_eq!(decision.citations[1].value, "postgres");
    }

    #[test]
    fn a_late_switch_splits_the_chain_but_same_day_rivals_have_no_winner() {
        let choice = event("old", 1, Role::Lead, Kind::Decision, "database", "Oak");
        let end = event("end", 6, Role::Lead, Kind::Change, "database", "Pine");
        let mut late = event("late", 4, Role::Lead, Kind::Change, "database", "Palm");
        late.message.learned_on = day(8);
        let rival = event("rival", 4, Role::Lead, Kind::Change, "database", "Elm");
        let mut items = [end, choice, late];
        let links = supersessions(&items);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].from.source_id, "old");
        assert_eq!(links[0].to.source_id, "late");
        assert_eq!(links[0].to, links[1].from);
        assert_eq!(links[1].to.source_id, "end");
        items[0] = rival;
        assert!(supersessions(&items).is_empty());
    }

    #[test]
    fn same_day_switches_keep_each_hop_without_giving_arrival_order_authority() {
        let choice = |id: &str, hour, kind, value: &str| {
            let mut e = event(id, 2, Role::Lead, kind, "database", value);
            e.origin.account_id = Some("studio".into());
            e.origin.actor_id = Some("ari".into());
            e.origin.sent_at = Some(day(2).and_hms_opt(hour, 0, 0).unwrap().and_utc());
            e
        };
        let first = choice("z", 10, Kind::Decision, "Oak");
        let middle = choice("m", 11, Kind::Change, "Palm");
        let last = choice("a", 12, Kind::Resolution, "Elm");
        let items = [last.clone(), middle, first.clone()];
        assert_eq!(at(&items, 2, 2)[0].value.as_deref(), Some("Elm"));
        let links = supersessions(&items);
        assert_eq!(links.len(), 2);
        for (from, to) in [("z", "m"), ("m", "a")] {
            assert!(
                links
                    .iter()
                    .any(|e| e.from.source_id == from && e.to.source_id == to)
            );
        }

        // A later clock time by itself cannot resolve a disagreement.
        let controls: [fn(&mut Evidence); 6] = [
            |e| e.origin.sent_at = None,
            |e| e.origin.sent_at = Some(day(2).and_hms_opt(10, 0, 0).unwrap().and_utc()),
            |e| e.origin.conversation_id = "elsewhere".into(),
            |e| e.origin.actor_id = Some("another-author".into()),
            |e| e.claims[0].kind = Kind::Decision,
            |e| {
                e.message.said_on = day(3);
                e.message.learned_on = day(3);
                e.origin.sent_at = Some(day(3).and_hms_opt(12, 0, 0).unwrap().and_utc());
                e.claims[0].effective_on = Some(day(2));
            },
        ];
        for change in controls {
            let mut rival = last.clone();
            change(&mut rival);
            let pair = [first.clone(), rival];
            assert_eq!(at(&pair, 3, 3)[0].status, Status::Conflict);
            assert!(supersessions(&pair).is_empty());
        }
    }

    #[test]
    fn conflict_survives_replay_and_a_new_claim_until_explicitly_resolved() {
        let key = "migration.owner";
        let mut items = vec![
            event("old", 1, Role::Lead, Kind::Decision, key, "Lex"),
            event("handover", 2, Role::Lead, Kind::Change, key, "Jo"),
            event("dispute", 3, Role::Lead, Kind::Decision, key, "Lex"),
            event("repeat", 4, Role::Lead, Kind::Decision, key, "Jo"),
            event("settled", 6, Role::Lead, Kind::Resolution, key, "Jo"),
        ];
        assert_eq!(at(&items, 1, 6)[0].value.as_deref(), Some("Lex"));
        assert_eq!(at(&items, 2, 6)[0].value.as_deref(), Some("Jo"));
        let disputed = at(&items, 4, 6);
        assert_eq!(disputed[0].status, Status::Conflict);
        assert_eq!(disputed[0].value, None);
        assert_eq!(disputed[0].citations.len(), 3);
        items.push(items[1].clone());
        items.reverse();
        assert_eq!(disputed, at(&items, 4, 6));
        let resolved = &at(&items, 6, 6)[0];
        assert_eq!(resolved.status, Status::Confirmed);
        assert_eq!(resolved.citations.len(), 1);
        assert_eq!(resolved.citations[0].source_id, "settled");
        let links = supersessions(&items);
        assert_eq!(links.len(), 4);
        assert!(disputed[0].citations.iter().all(|source| {
            links.iter().any(|link| {
                link.reason == LinkReason::Resolution
                    && link.from.source_id == source.source_id
                    && link.to.source_id == "settled"
            })
        }));
    }

    #[test]
    fn correction_fixes_a_promise_retroactively_but_change_preserves_history() {
        let key = "migration.deadline";
        let mut promise = event(
            "promise",
            2,
            Role::Participant,
            Kind::Commitment,
            key,
            "2027-04-09",
        );
        promise.claims[0].reason = Some("the test window closes".into());
        let correction = event(
            "repair",
            5,
            Role::Participant,
            Kind::Correction,
            key,
            "2027-04-12",
        );
        let change = event(
            "move",
            8,
            Role::Participant,
            Kind::Change,
            key,
            "2027-04-16",
        );
        let items = [change, correction, promise];
        assert_eq!(at(&items, 3, 4)[0].value.as_deref(), Some("2027-04-09"));
        let repaired = &at(&items, 3, 8)[0];
        assert_eq!(repaired.value.as_deref(), Some("2027-04-12"));
        assert_eq!(repaired.effective_on, Some(day(2)));
        assert_eq!(repaired.reason.as_deref(), Some("the test window closes"));
        assert_eq!(repaired.citations[0].source_id, "repair");
        assert_eq!(repaired.citations[1].source_id, "promise");
        let changed = &at(&items, 8, 8)[0];
        assert_eq!(changed.value.as_deref(), Some("2027-04-16"));
        assert_eq!(changed.effective_on, Some(day(8)));
        assert_eq!(changed.reason, None);
        let links = supersessions(&items);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].reason, LinkReason::Correction);
        assert_eq!(links[0].effective_on, day(2));
        assert_eq!(links[0].from.source_id, "promise");
        assert_eq!(links[0].to.source_id, "repair");
        assert_eq!(links[1].from, links[0].to);
        assert_eq!(links[1].reason, LinkReason::Change);
        assert_eq!(links[1].effective_on, day(8));
    }

    #[test]
    fn missing_or_mismatched_source_cannot_anchor_a_correction() {
        let key = "migration.deadline";
        let original = event(
            "original",
            2,
            Role::Participant,
            Kind::Commitment,
            key,
            "2027-04-10",
        );
        let mut other = event(
            "other",
            5,
            Role::Participant,
            Kind::Correction,
            key,
            "2027-04-12",
        );
        other.message.speaker = "Lex".into();
        other.claims[0].effective_on = Some(day(2));
        assert!(at(std::slice::from_ref(&other), 3, 6).is_empty());
        assert_eq!(
            at(std::slice::from_ref(&other), 6, 6)[0].status,
            Status::Reported
        );
        let current = &at(&[other, original], 6, 6)[0];
        assert_eq!(current.value.as_deref(), Some("2027-04-10"));
        assert_eq!(current.citations.len(), 1);
    }

    #[test]
    fn former_owner_cannot_change_deadline_after_handover() {
        let key = "migration.deadline";
        let mut promise = event(
            "first",
            1,
            Role::Participant,
            Kind::Commitment,
            key,
            "2027-04-18",
        );
        promise.claims.push(Claim {
            key: "migration.owner".into(),
            value: promise.message.speaker.clone(),
            previous_value: None,
            kind: Kind::Commitment,
            effective_on: None,
            reason: None,
        });
        let handover = event(
            "handover",
            4,
            Role::Lead,
            Kind::Change,
            "migration.owner",
            "Lex",
        );
        let moved = event("new", 7, Role::Participant, Kind::Change, key, "2027-04-20");
        let answers = at(&[moved, promise, handover], 8, 8);
        assert_eq!(answers[0].value.as_deref(), Some("2027-04-18"));
        assert_eq!(answers[1].value.as_deref(), Some("Lex"));
    }

    #[test]
    fn only_an_owner_can_confirm_participant_completion() {
        let owner = event(
            "promise",
            1,
            Role::Participant,
            Kind::Commitment,
            "migration.owner",
            "Ari",
        );
        let completion = event(
            "finished",
            4,
            Role::Participant,
            Kind::Completion,
            "migration.status",
            "completed",
        );
        assert_eq!(at(std::slice::from_ref(&owner), 4, 4).len(), 1);
        assert_eq!(
            at(std::slice::from_ref(&completion), 4, 4)[0].status,
            Status::Reported
        );
        let mut items = vec![owner, completion];
        assert_eq!(at(&items, 4, 4)[1].status, Status::Confirmed);
        items.push(event(
            "reassign",
            3,
            Role::Lead,
            Kind::Change,
            "migration.owner",
            "Lex",
        ));
        assert_eq!(at(&items, 4, 4)[1].status, Status::Reported);
    }
}
