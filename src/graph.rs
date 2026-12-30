//! Directed replacements between concrete claims. Original rows, extraction
//! versions and earlier interpretations survive a change in the timeline.
use crate::{
    model::{Author, ClaimLink, Evidence, Kind, Lens, LinkReason, Origin, Role, SourceRef, Status},
    resolve::{Endings, Limit, supersessions_with},
    store::{EXTRACTOR, LabError, Store, read_source, snapshot, valid_id, visible_origin},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use tokio_postgres::{GenericClient, IsolationLevel, Transaction, types::Json};

fn source(e: &Evidence) -> SourceRef {
    SourceRef {
        source_id: e.message.source_id.clone(),
        revision: e.message.revision,
    }
}

fn native_author(e: &Evidence) -> Option<Author<'_>> {
    let m = &e.message;
    let author = e.origin.author(&m.project, &m.source_id, &m.speaker)?;
    (m.role == Role::Lead && matches!(author, Author::Native { .. })).then_some(author)
}

fn explicit_choice(e: &Evidence, key: &str) -> bool {
    let mut claims = e.claims.iter().filter(|c| c.key == key);
    claims.next().is_some_and(|c| {
        c.explicit_default() || matches!(c.kind, Kind::Decision | Kind::Change | Kind::Resolution)
    }) && claims.next().is_none()
}

// A native prompt edit creates a distinct source. A verified cut tells us
// which two prompts to compare, never that a suggestion became a decision.
fn revision_links(before: &Evidence, after: &Evidence, links: &mut Vec<ClaimLink>) {
    let edit = before.message.source_id != after.message.source_id;
    if edit
        && (before.origin.conversation_id != after.origin.conversation_id
            || native_author(before).is_none_or(|a| Some(a) != native_author(after)))
    {
        return;
    }
    for claim in &after.claims {
        let replaced = if edit {
            explicit_choice(before, &claim.key) && explicit_choice(after, &claim.key)
        } else {
            before.claims.iter().any(|old| old.key == claim.key)
        };
        if replaced {
            links.push(ClaimLink {
                key: claim.key.clone(),
                from: source(before),
                to: source(after),
                reason: LinkReason::Revision,
                effective_on: claim.effective_on.unwrap_or(after.message.said_on),
            });
        }
    }
}

// Before v8 a shared display name could attach a correction or a participant's
// change to someone else's claim. Refresh cannot rebuild withdrawn endpoints.
// Check only author metadata, retaining both the originals and the old links.
pub(crate) async fn retire_misattributed(tx: &Transaction<'_>) -> Result<()> {
    let rows = tx
        .query(
            "SELECT c.link_id,c.project,c.from_source,c.to_source,
                    a.speaker AS from_speaker,b.speaker AS to_speaker,
                    x.location AS from_origin,y.location AS to_origin
             FROM gm.claim_links c
             JOIN gm.origins a ON (a.project,a.source_id)=(c.project,c.from_source)
             JOIN gm.origins b ON (b.project,b.source_id)=(c.project,c.to_source)
             LEFT JOIN gm.locations x ON (x.project,x.source_id)=(c.project,c.from_source)
                 AND x.revision IS NULL
             LEFT JOIN gm.locations y ON (y.project,y.source_id)=(c.project,c.to_source)
                 AND y.revision IS NULL
             WHERE c.retired_at IS NULL AND c.extractor_version < 8
               AND (c.reason='correction' OR (b.role='participant' AND c.reason='change'))",
            &[],
        )
        .await?;
    let mut retire = Vec::new();
    for row in rows {
        let project = row.try_get("project")?;
        let from: Option<Json<Origin>> = row.try_get("from_origin")?;
        let to: Option<Json<Origin>> = row.try_get("to_origin")?;
        if let (Some(Json(from)), Some(Json(to))) = (from, to)
            && let Some(author) = from.author(
                project,
                row.try_get("from_source")?,
                row.try_get("from_speaker")?,
            )
            && Some(author)
                == to.author(
                    project,
                    row.try_get("to_source")?,
                    row.try_get("to_speaker")?,
                )
        {
            continue;
        }
        retire.push(row.try_get::<_, i64>("link_id")?);
    }
    if !retire.is_empty() {
        tx.execute(
            "UPDATE gm.claim_links SET retired_at=clock_timestamp()
             WHERE retired_at IS NULL AND link_id=ANY($1)",
            &[&retire],
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn refresh(tx: &Transaction<'_>, project: &str) -> Result<()> {
    // Workers can finish in either order. The final worker publishes links
    // in the same transaction as its claims.
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended($1,270031))",
        &[&project],
    )
    .await?;
    if tx
        .query_one(
            "SELECT EXISTS (SELECT FROM gm.sources s JOIN gm.origins o USING(project,source_id)
        WHERE s.project=$1 AND o.revoked_at IS NULL AND s.state <> 'ready')",
            &[&project],
        )
        .await?
        .get(0)
    {
        return Ok(());
    }
    let rows = tx.query(
        "SELECT s.*,o.speaker,o.role,l.location,slot.native_position,
                slot.reverted_at IS NOT NULL AS reverted, replacement.source_id AS replaced_by
         FROM gm.sources s
         JOIN gm.origins o USING(project,source_id)
         JOIN gm.locations l ON (l.project,l.source_id)=(s.project,s.source_id) AND l.revision IS NULL
         LEFT JOIN (gm.intake_slots slot JOIN gm.intake_sessions i USING(session_id))
           ON i.project=s.project AND slot.source_id=s.source_id
           AND slot.session_id IN (l.location->>'conversation_id', 'fiction-exec-'||(l.location->>'conversation_id'))
         LEFT JOIN gm.intake_slots replacement ON replacement.session_id=slot.session_id
           AND replacement.source_id=slot.replaced_by AND slot.part='prompt' AND replacement.part='prompt'
           AND slot.prompt_key='' AND replacement.prompt_key=''
         WHERE s.project=$1 AND o.revoked_at IS NULL AND s.state='ready' AND s.extractor_version=$2
         ORDER BY s.source_id,s.revision", &[&project,&EXTRACTOR]).await?;
    let mut latest: Vec<Evidence> = Vec::new();
    let mut links = Vec::new();
    let mut reverted = BTreeMap::new();
    for r in rows {
        let current = Evidence {
            message: read_source(&r)?,
            origin: visible_origin(&r, None)?,
            references: vec![],
            claims: r.try_get::<_, Json<_>>("claims")?.0,
        };
        if r.try_get::<_, bool>("reverted")? {
            reverted.insert(
                current.message.source_id.clone(),
                r.try_get::<_, Option<String>>("replaced_by")?,
            );
        }
        if let Some(prior) = latest.last_mut()
            && prior.message.source_id == current.message.source_id
        {
            revision_links(prior, &current, &mut links);
            *prior = current;
        } else {
            latest.push(current);
        }
    }
    let context = if has_branch(&latest) {
        branch_context(tx, project, None).await?
    } else {
        Endings::default()
    };
    // Keep earlier transitions into an edited-out choice. Its only new
    // successor can be the exact replacement, never a later unrelated turn.
    links.extend(
        supersessions_with(&latest, &context)
            .into_iter()
            .filter(|link| !reverted.contains_key(&link.from.source_id)),
    );
    if !reverted.is_empty() {
        let by_id: BTreeMap<_, _> = latest
            .iter()
            .map(|e| (e.message.source_id.as_str(), e))
            .collect();
        for (id, replacement) in &reverted {
            if let Some(next) = replacement.as_deref().and_then(|to| by_id.get(to)) {
                revision_links(by_id[id.as_str()], next, &mut links);
            }
        }
    }
    let mut wanted: BTreeSet<_> = links.into_iter().collect();
    // Keep hidden endpoint relationships internal. Losing access to a newer
    // choice must never silently reinstate its predecessor.
    let old = tx
        .query(
            "SELECT c.* FROM gm.claim_links c
        JOIN gm.origins a ON (a.project,a.source_id)=(c.project,c.from_source)
        JOIN gm.origins b ON (b.project,b.source_id)=(c.project,c.to_source)
        WHERE c.project=$1 AND c.retired_at IS NULL
          AND a.revoked_at IS NULL AND b.revoked_at IS NULL",
            &[&project],
        )
        .await?;
    let mut retire = Vec::new();
    for row in &old {
        if row.try_get::<_, i32>("extractor_version")? != EXTRACTOR
            || !wanted.remove(&decode_link(row)?)
        {
            retire.push(row.try_get::<_, i64>("link_id")?);
        }
    }
    if !retire.is_empty() {
        tx.execute(
            "UPDATE gm.claim_links SET retired_at=clock_timestamp() WHERE link_id=ANY($1)",
            &[&retire],
        )
        .await?;
    }
    if !wanted.is_empty() {
        tx.execute(
            "INSERT INTO gm.claim_links
             (project,claim_key,from_source,from_revision,to_source,to_revision,reason,effective_on,extractor_version)
             SELECT $1,l->>'key',l#>>'{from,source_id}',(l#>>'{from,revision}')::integer,
                 l#>>'{to,source_id}',(l#>>'{to,revision}')::integer,l->>'reason',
                 (l->>'effective_on')::date,$2 FROM jsonb_array_elements($3::jsonb) l
             ON CONFLICT DO NOTHING", &[&project,&EXTRACTOR,&Json(&wanted)]).await?;
    }
    Ok(())
}

fn decode_link(row: &tokio_postgres::Row) -> Result<ClaimLink> {
    Ok(ClaimLink {
        from: SourceRef {
            source_id: row.try_get("from_source")?,
            revision: row.try_get("from_revision")?,
        },
        to: SourceRef {
            source_id: row.try_get("to_source")?,
            revision: row.try_get("to_revision")?,
        },
        key: row.try_get("claim_key")?,
        reason: serde_json::from_value(Value::String(row.try_get("reason")?))?,
        effective_on: row.try_get("effective_on")?,
    })
}

pub(crate) fn has_branch(evidence: &[Evidence]) -> bool {
    evidence
        .iter()
        .any(|e| e.origin.native_position.is_some_and(|p| p.fork.is_some()))
}

// A branch with no relevant claims can connect two other conversations.
// Read only private cut positions in this project, never another thread's
// words. These positions can order received evidence, never grant access.
async fn branch_context(
    db: &impl GenericClient,
    project: &str,
    known_by: Option<chrono::NaiveDate>,
) -> Result<Endings> {
    let mut context = Endings::default();
    for row in db
        .query(
            "SELECT DISTINCT COALESCE('fiction-exec-'||(k.native_position->>'generation'),i.session_id),
            COALESCE(k.native_position->'inherited', k.native_position #> '{fork,base}')
         FROM gm.intake_sessions i JOIN gm.intake_slots k USING(session_id)
         WHERE i.project=$1 AND (k.native_position #>> '{fork,base,thread_id}' IS NOT NULL
                                  OR k.native_position #>> '{inherited,thread_id}' IS NOT NULL)
           AND ($2::date IS NULL OR k.observed_at::date <= $2)",
            &[&project, &known_by],
        )
        .await?
    {
        if let Some(id) = row.try_get::<_, &str>(0)?.strip_prefix("fiction-exec-") {
            context
                .branches
                .insert(uuid::Uuid::parse_str(id)?, row.try_get::<_, Json<_>>(1)?.0);
        }
    }
    Ok(context)
}

// Only negative constraints cross a visibility boundary. Read no dormant or
// withdrawn value, quotation or explanation. Keep effective time separate from
// when we learned of the change, even after late evidence rewires the graph.
pub(crate) async fn endings(
    db: &impl GenericClient,
    project: &str,
    lens: &Lens,
    evidence: &[Evidence],
) -> Result<Endings> {
    let rows = db.query(
        "WITH hidden AS MATERIALIZED (
           SELECT DISTINCT ON (o.source_id) o.source_id,o.speaker,o.role,s.revision,s.said_on
           FROM gm.origins o JOIN gm.sources s USING(project,source_id)
           WHERE o.project=$1 AND (o.revoked_at IS NOT NULL OR o.forgotten_at IS NOT NULL)
             AND ($2::date IS NULL OR s.learned_on <= $2)
           ORDER BY o.source_id, s.revision DESC
         )
         SELECT e->>'key', COALESCE((e->>'effective_on')::date, h.said_on),
              e->>'kind', CASE WHEN e->>'kind'='open' THEN h.speaker END,
              loc.source_id,
              CASE WHEN COALESCE((e->>'effective_on')::date, h.said_on)=h.said_on
                   THEN loc.location ELSE loc.location - 'sent_at' END AS location,
              slot.identity_known_on,slot.time_known_on,slot.native_position
           FROM hidden h
           -- Rebuilding clears the working version. If access ends before
           -- the worker runs, retain the last completed negative constraints
           -- for this exact revision without reading its text or claims.
           CROSS JOIN LATERAL (
              SELECT ch.endings FROM gm.claim_history ch
              WHERE (ch.project,ch.source_id,ch.revision)=($1,h.source_id,h.revision)
              ORDER BY ch.extractor_version DESC LIMIT 1
           ) c
           LEFT JOIN gm.locations loc ON loc.project=$1 AND loc.source_id=h.source_id AND loc.revision IS NULL
           LEFT JOIN (gm.intake_slots slot JOIN gm.intake_sessions i USING(session_id))
              ON i.project=$1 AND slot.source_id=h.source_id
              AND slot.session_id IN (loc.location->>'conversation_id', 'fiction-exec-'||(loc.location->>'conversation_id'))
           CROSS JOIN LATERAL jsonb_array_elements(c.endings) e
           WHERE h.role='lead'
         UNION ALL
         SELECT c.claim_key,c.effective_on,c.reason,c.from_source,NULL,NULL,NULL,NULL,NULL
           FROM hidden h JOIN gm.claim_links c ON c.project=$1 AND
            (c.to_source,c.to_revision)=(h.source_id,h.revision)
           WHERE c.retired_at IS NULL AND
             (c.reason='correction' OR (h.role='participant' AND c.reason='change'))
         UNION ALL
         SELECT c.claim_key,c.effective_on,'missing',c.to_source,NULL,NULL,NULL,NULL,NULL
           FROM hidden h JOIN gm.claim_links c ON c.project=$1 AND c.from_source=h.source_id
           WHERE c.retired_at IS NULL AND c.reason='correction'",
         &[&project,&lens.known_by]).await?;
    let mut limits = if has_branch(evidence) || !rows.is_empty() {
        branch_context(db, project, lens.known_by).await?
    } else {
        Endings::default()
    };
    for r in rows {
        // A reopening needs the original author even without a timestamp.
        // A legacy source without an origin cannot establish that identity.
        let origin = match r.try_get::<_, Option<&str>>("source_id")? {
            Some(id) => Some((id, Box::new(visible_origin(&r, lens.known_by)?))),
            None => None,
        };
        let kind = match r.try_get::<_, &str>(2)? {
            "open" => {
                let Some((id, origin)) = origin else {
                    continue;
                };
                Limit::ReopenedBy(r.try_get(3)?, id.to_owned(), origin)
            }
            "correction" => Limit::Corrected(r.try_get(3)?),
            "missing" => Limit::MissingOriginal(r.try_get(3)?),
            "change" | "resolution" => {
                Limit::Change(origin.map(|(_, o)| o).filter(|o| o.sent_at.is_some()))
            }
            _ => anyhow::bail!("Unknown transition"),
        };
        limits.add(r.try_get(0)?, r.try_get(1)?, kind);
    }
    Ok(limits)
}

/// History pages are ordered by observation date, revision and scoped identity.
/// The cursor only locates an already-visible result, never grants access.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceRequest {
    pub project: Option<String>,
    pub query: Option<String>,
    pub words: Option<String>,
    pub source_id: Option<String>,
    pub revision: Option<i32>,
    pub cursor: Option<String>,
}

impl TraceRequest {
    pub(crate) fn validate(&self) -> Result<Option<(&str, &str, i32)>> {
        if let Some(id) = self.project.as_deref() {
            valid_id(id)?;
        }
        match (self.query.as_deref(), self.words.as_deref(), self.source_id.as_deref()) {
            (Some(q), None, None)
                if (3..=256).contains(&q.trim().len()) && q.len() <= 256
                    && !q.chars().any(char::is_control) && self.revision.is_none() => {}
            (None,Some(w),None)
                if (3..=256).contains(&w.trim().len()) && w.len()<=256
                    && w.bytes().all(|c|c.is_ascii_alphabetic() || c==b' ')
                    && self.revision.is_none()=>{}
            (None,None,Some(id)) if self.project.is_some() && self.revision.is_none_or(|r| r>0) => valid_id(id)?,
            _ => return Err(LabError::Invalid(
                "Specify one literal topic, plain English words, or a project and source ID with an optional revision.",
            ).into()),
        }
        let Some(cursor) = self.cursor.as_deref() else {
            return Ok(None);
        };
        let invalid = || LabError::Invalid("Restart the history search with the original filters.");
        let mut fields = cursor.split(':');
        let project = fields.next().ok_or_else(invalid)?;
        let source = fields.next().ok_or_else(invalid)?;
        let raw = fields.next().ok_or_else(invalid)?;
        let rev = raw.parse::<i32>().map_err(|_| invalid())?;
        if fields.next().is_some()
            || valid_id(project).is_err()
            || valid_id(source).is_err()
            || rev <= 0
            || rev.to_string() != raw
            || self.revision.is_some()
            || self.project.as_deref().is_some_and(|p| p != project)
            || self.source_id.as_deref().is_some_and(|s| s != source)
        {
            return Err(invalid().into());
        }
        Ok(Some((project, source, rev)))
    }
}

impl Store {
    /// Explicit history only. A match never changes authority or visibility.
    pub async fn trace_memory(
        &self,
        project: Option<&str>,
        query: Option<&str>,
        source_id: Option<&str>,
    ) -> Result<Value> {
        self.trace_page(&TraceRequest {
            project: project.map(str::to_owned),
            query: query.map(str::to_owned),
            source_id: source_id.map(str::to_owned),
            ..TraceRequest::default()
        })
        .await
    }

    pub async fn trace_page(&self, request: &TraceRequest) -> Result<Value> {
        let anchor = request.validate()?;
        let project = request.project.as_deref();
        let query = request.query.as_deref();
        let words = request.words.as_deref().map(str::trim);
        let source_id = request.source_id.as_deref();
        let mut db = self.client().await?;
        let tx = db
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        // Exact IDs never cross scopes. A revoked original can't be found
        // directly, through another version, or as an edge endpoint.
        // Word forms are a discovery aid only. Match in one sentence, and
        // require ignored words literally so a negation isn't dropped. A
        // query consisting solely of stop words cannot broaden the search.
        let rows=tx.query(
            "WITH terms AS MATERIALIZED (
               SELECT plainto_tsquery('english', $9::text) AS needed,
                      ARRAY(SELECT w FROM unnest(string_to_array(lower($9),' ')) w
                       WHERE w<>'' AND length(to_tsvector('english',w))=0) AS common
               WHERE $9 IS NOT NULL
             ), permitted AS NOT MATERIALIZED (
             SELECT s.*,o.speaker,o.role,o.forgotten_at IS NOT NULL AS dormant,l.location,
                EXISTS (SELECT FROM gm.intake_slots k JOIN gm.intake_sessions i USING(session_id)
                     WHERE i.project=s.project AND k.source_id=s.source_id AND k.reverted_at IS NOT NULL) AS reverted
             FROM gm.sources s JOIN gm.origins o USING(project,source_id)
             JOIN gm.locations l ON (l.project,l.source_id)=(s.project,s.source_id) AND l.revision IS NULL
             WHERE o.revoked_at IS NULL AND ($1::text IS NULL OR s.project=$1)
               AND s.state='ready' AND s.extractor_version=$4 AND ($5::integer IS NULL OR s.revision=$5)
               AND (s.claims='[]'::jsonb OR EXISTS
                    (SELECT FROM jsonb_array_elements(s.claims) c WHERE c->>'kind'<>'inference'))
               AND (s.source_id=$3 OR ($2::text IS NOT NULL AND
                  (strpos(lower(s.body),lower($2))>0 OR strpos(lower(o.speaker),lower($2))>0
                    OR strpos(lower(l.location->>'conversation'),lower($2))>0
                    OR strpos(lower(l.location->>'project'),lower($2))>0
                    OR EXISTS (SELECT FROM jsonb_array_elements(s.claims) c
                       WHERE c->>'kind'<>'inference' AND lower(c->>'key')=lower($2))))
                  OR ($9 IS NOT NULL AND EXISTS (
                       SELECT FROM terms t, regexp_split_to_table(s.body, '[.!?;\n]+') line
                       WHERE to_tsvector('english',line) @@ t.needed
                         AND (cardinality(t.common)=0 OR
                           tsvector_to_array(to_tsvector('simple',line)) @> t.common))))
             ), anchor AS (
                SELECT learned_on,revision,project,source_id FROM permitted
                 WHERE (project,source_id,revision)=($6::text,$7::text,$8::integer)
             )
             SELECT p.* FROM permitted p
             WHERE $6 IS NULL OR EXISTS (
                SELECT FROM anchor a WHERE p.learned_on < a.learned_on
                   OR (p.learned_on = a.learned_on AND p.revision < a.revision)
                   OR (p.learned_on = a.learned_on AND p.revision = a.revision
                       AND (p.project,p.source_id)>(a.project,a.source_id)))
             ORDER BY p.learned_on DESC,p.revision DESC,p.project,p.source_id LIMIT 11",
            &[&project,&query.map(str::trim),&source_id,&EXTRACTOR,&request.revision,
              &anchor.map(|a|a.0), &anchor.map(|a|a.1), &anchor.map(|a|a.2),&words]).await?;
        if anchor.is_some() && rows.is_empty() {
            return Err(LabError::Invalid(
                "History changed or the cursor does not match. Restart the search.",
            )
            .into());
        }
        let mut more = rows.len() > 10;
        let mut matches = Vec::new();
        let mut cache = BTreeMap::new();
        let mut used = 0;
        let mut last = String::new();
        for row in rows.iter().take(10) {
            let message = read_source(row)?;
            let id = &message.project;
            if !cache.contains_key(id) {
                cache.insert(id.clone(), snapshot(&tx, id, Lens::default()).await?);
            }
            let view = &cache[id];
            let claims: Json<Vec<crate::model::Claim>> = row.try_get("claims")?;
            let keys: BTreeSet<&str> = claims
                .0
                .iter()
                .filter(|c| c.kind != Kind::Inference)
                .map(|c| c.key.as_str())
                .collect();
            let current: Vec<_> = view
                .answers
                .iter()
                .filter(|a| {
                    keys.contains(a.key.as_str())
                        && !(a.key.starts_with("default.") && a.status == Status::Suggested)
                })
                .collect();
            let edges = tx
                .query(
                    "SELECT c.* FROM gm.claim_links c
                 JOIN gm.origins a ON (a.project,a.source_id)=(c.project,c.from_source)
                 JOIN gm.origins b ON (b.project,b.source_id)=(c.project,c.to_source)
                 WHERE c.project=$1 AND ((c.from_source=$2 AND c.from_revision=$3)
                                    OR (c.to_source=$2 AND c.to_revision=$3))
                   AND c.retired_at IS NULL AND a.revoked_at IS NULL AND b.revoked_at IS NULL
                 ORDER BY c.claim_key,c.effective_on,c.from_source,c.from_revision,c.to_source,c.to_revision",
                    &[id, &message.source_id, &message.revision],
                )
                .await?;
            let (outgoing, incoming): (Vec<_>, Vec<_>) = edges
                .iter()
                .map(decode_link)
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .partition(|edge| {
                    edge.from.source_id == message.source_id
                        && edge.from.revision == message.revision
                });
            let mut item = serde_json::to_value(message)?;
            item["origin"] = row.try_get::<_, Json<Value>>("location")?.0;
            item["dormant"] = json!(row.try_get::<_, bool>("dormant")?);
            if row.try_get::<_, bool>("reverted")? {
                item["reverted"] = json!(true);
            }
            item["superseded_by"] = json!(outgoing);
            item["supersedes"] = json!(incoming);
            item["current"] = json!(current);
            let ended: Vec<_> = view
                .superseded_keys
                .iter()
                .filter(|key| keys.contains(key.as_str()))
                .collect();
            if !ended.is_empty() {
                item["superseded_keys"] = json!(ended);
            }
            item["incomplete"] = json!(
                view.pending > 0 || view.failed > 0 || view.awaiting_transcript || view.excluded
            );
            let len = serde_json::to_vec(&item)?.len();
            if used + len > 120 * 1024 {
                if matches.is_empty() {
                    return Err(LabError::Invalid(
                        "This source has too many related claims for one trace.",
                    )
                    .into());
                }
                more = true;
                break;
            }
            last = format!(
                "{}:{}:{}",
                row.try_get::<_, &str>("project")?,
                row.try_get::<_, &str>("source_id")?,
                row.try_get::<_, i32>("revision")?
            );
            matches.push(item);
            used += len;
        }
        tx.commit().await?;
        let mut page = json!({"matches":matches,"more":more,
            "guidance":"History is context. Use current answers for decisions and recheck before acting. Edited-out turns marked reverted are history only. Other dormant sources stay dormant until explicitly restored."});
        if words.is_some() {
            page["match_note"] = json!(
                "Possible English word matches. Different meanings can share a word form. Check the original wording, including negation, attribution and scope, before using a result."
            );
        }
        if more {
            page["next_cursor"] = json!(last);
        }
        Ok(page)
    }
}
