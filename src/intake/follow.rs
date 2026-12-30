//! Scratch-only automatic replay. There is no user-supplied path or Codex home
//! discovery. Only this test database's private synthetic folder is eligible.
use super::{
    ATLAS, Action, ExecFixture, FixtureProject, MAX_EVENT, Session, exec_fixture, index, transcript,
};
use crate::store::{Store, valid_id};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File, Metadata},
    io::{BufRead, BufReader, Read, Seek},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::AsyncSeekExt,
    task::{JoinSet, spawn_blocking},
    time::{MissedTickBehavior, interval},
};
use uuid::Uuid;

fn folder(socket: &str, database: &str) -> Result<PathBuf> {
    valid_id(database)?;
    ensure!(
        database.starts_with("gm27_test_"),
        "Fixture replay requires a disposable test database"
    );
    let socket = Path::new(socket);
    let base = socket.parent().context("Missing lab directory")?;
    ensure!(
        socket.is_absolute() && socket.ends_with("run") && base.ends_with(".local"),
        "Expected the private lab socket"
    );
    let root = base.join("rehearsals").join(database);
    private_tree(&root)?;
    Ok(root)
}

fn private_tree(root: &Path) -> Result<()> {
    for path in root.ancestors().take(3) {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.mode() & 0o077 == 0,
            "Expected a private rehearsal directory"
        );
    }
    Ok(())
}

// Metadata avoids reading unchanged snapshots on every poll. Reconciliation
// still checks the entire accepted prefix whenever the file changes.
type Stamp = (u64, u64, u64, i64, i64, i64, i64);
fn stamp(meta: &Metadata) -> Stamp {
    (
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    )
}

// Only the new test profile inside this scratch directory is eligible.
// Never consult CODEX_HOME, a transcript path from a hook or the user's home.
fn exec_rollouts(root: &Path) -> Result<Vec<(String, Option<Uuid>, PathBuf)>> {
    let mut dir = root.to_owned();
    for name in ["codex", "sessions"] {
        dir.push(name);
        if !dir
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0)
        {
            return Ok(vec![]);
        }
    }
    let mut dirs = vec![dir];
    for digits in [4, 2, 2] {
        let mut next = Vec::new();
        for dir in dirs {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                if name.as_encoded_bytes().len() == digits
                    && name.as_encoded_bytes().iter().all(u8::is_ascii_digit)
                    && let Ok(m) = entry.path().symlink_metadata()
                    && m.is_dir()
                    && m.mode() & 0o077 == 0
                {
                    next.push(entry.path());
                }
            }
        }
        dirs = next;
    }
    let mut logs = Vec::new();
    for dir in dirs {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some((id, generation)) = name.to_str().and_then(rollout_name) {
                logs.push((id, generation, entry.path()));
            }
        }
    }
    Ok(logs)
}
// A suffix is a physical file version within the same logical thread.
// Never choose a winner from its timestamp, modification time or UUID.
fn rollout_name(name: &str) -> Option<(String, Option<Uuid>)> {
    let rest = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    let (date, tail) = rest.split_at_checked(19)?;
    chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H-%M-%S").ok()?;
    let tail = tail.strip_prefix('-')?;
    let (id, generation) = match tail.split_once('_') {
        Some((id, version)) => (id, Some(uuid(version)?)),
        None => (tail, None),
    };
    Some((format!("fiction-exec-{}", uuid(id)?), generation))
}

fn uuid(text: &str) -> Option<Uuid> {
    let id = Uuid::try_parse(text).ok()?;
    (!id.is_nil() && id.to_string() == text).then_some(id)
}

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
struct Candidate {
    path: PathBuf,
    stamp: Stamp,
    generation: Option<Uuid>,
}

#[derive(Clone, PartialEq, Eq, Default)]
struct Group {
    files: Vec<Candidate>,
    index: Option<index::IndexStamp>,
}

impl Group {
    // Hash the ordered filenames and metadata, never the transcript text.
    // Keep the shared profile index separate since other sessions update it.
    fn checkpoint(&self) -> Result<Vec<u8>> {
        let mut bytes = Sha256::digest(serde_json::to_vec(&self.files)?).to_vec();
        if let Some(index) = &self.index {
            bytes.extend_from_slice(&Sha256::digest(serde_json::to_vec(index)?));
        }
        Ok(bytes)
    }

    fn matches(
        &self,
        root: &Path,
        id: &str,
        saved: &[u8],
        generation: Option<&str>,
    ) -> Result<bool> {
        let observed = self.checkpoint()?;
        if observed == saved {
            return Ok(true);
        }
        if saved.len() != 64 || observed.len() != 64 || saved[..32] != observed[..32] {
            return Ok(false);
        }
        // Only the shared index changed. Verify this thread's selection
        // against the eligible files before letting it remain current.
        let session = id
            .strip_prefix("fiction-exec-")
            .and_then(uuid)
            .context("Missing fixture id")?;
        Ok(self
            .active(root, session)?
            .generation
            .map(|v| v.to_string())
            .as_deref()
            == generation)
    }

    fn active(&self, root: &Path, session: Uuid) -> Result<&Candidate> {
        // Even a lone original can already be obsolete if Codex selected
        // an edit whose file has not yet arrived in the private directory.
        let path = index::active(root, session)?;
        ensure!(
            Some(index::stamp(root)?) == self.index,
            "Changed fixture index"
        );
        self.files
            .iter()
            .find(|file| file.path.as_os_str() == path.as_os_str())
            .context("No matching active fixture")
    }
}

fn list(path: &Path) -> Result<HashMap<String, Group>> {
    private_tree(path)?;
    let mut candidates = exec_rollouts(path)?;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".jsonl"))
            && id.starts_with("fiction-")
            && !id.starts_with("fiction-exec-")
            && valid_id(id).is_ok()
        {
            candidates.push((id.to_owned(), None, entry.path()));
        }
    }
    let mut found: HashMap<String, Group> = HashMap::new();
    for (id, generation, candidate) in candidates {
        if let Ok(meta) = candidate.symlink_metadata() {
            // A named version that is unsafe cannot silently disappear from
            // selection. Opening the chosen file will reject it before I/O.
            found.entry(id).or_default().files.push(Candidate {
                path: candidate,
                stamp: stamp(&meta),
                generation,
            });
        }
    }
    let mut stamp = None;
    for (id, group) in &mut found {
        group.files.sort_by(|a, b| a.path.cmp(&b.path));
        if id.starts_with("fiction-exec-") {
            group.index = stamp.get_or_insert_with(|| index::stamp(path).ok()).clone();
        }
    }
    Ok(found)
}

// A caller can read while the watcher is stopped or waiting for a row lock.
// Use the same private directory and selection rules as the watcher, without
// opening any transcript or changing database state during a read.
pub(crate) async fn changed_groups(
    db: &impl tokio_postgres::GenericClient,
    projects: &[&str],
) -> Result<HashSet<String>> {
    let rows = db
        .query(
            "SELECT project,session_id,native_generation,watched_version,
                current_setting('unix_socket_directories'),current_database()::text
         FROM gm.intake_sessions WHERE project=ANY($1::text[])
           AND watched_version IS NOT NULL AND NOT paused",
            &[&projects],
        )
        .await?;
    if rows.is_empty() {
        return Ok(HashSet::new());
    }
    spawn_blocking(move || -> Result<HashSet<String>> {
        let root = folder(rows[0].try_get(4)?, rows[0].try_get(5)?).ok();
        let found = root.as_ref().and_then(|dir| list(dir).ok());
        let mut changed = HashSet::new();
        for row in rows {
            let id: &str = row.try_get(1)?;
            let same = if let (Some(root), Some(group)) =
                (&root, found.as_ref().and_then(|all| all.get(id)))
            {
                group
                    .matches(root, id, row.try_get(3)?, row.try_get(2)?)
                    .unwrap_or(false)
            } else {
                false
            };
            if !same {
                changed.insert(row.try_get(0)?);
            }
        }
        Ok(changed)
    })
    .await?
}

#[derive(Clone)]
struct Selection {
    root: PathBuf,
    id: String,
    group: Group,
}

struct Prefix {
    file: Candidate,
    cut: crate::model::HistoryBase,
    route: exec_fixture::Route,
}

pub(super) struct Fixture {
    pub(super) reader: tokio::io::BufReader<tokio::fs::File>,
    path: PathBuf,
    expected: Stamp,
    selection: Option<Selection>,
    prefixes: Vec<Prefix>,
    fork: Option<crate::model::Fork>,
    pub(super) generation: Option<Uuid>,
}

fn check_version(meta: &Metadata, prior: Stamp) -> Result<Stamp> {
    let next = stamp(meta);
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && (next == prior || (next.0 == prior.0 && next.1 == prior.1 && next.2 > prior.2)),
        "Fixture changed while reading"
    );
    Ok(next)
}

impl Fixture {
    pub(super) fn checkpoint(&self) -> Result<Vec<u8>> {
        if let Some(selection) = &self.selection {
            return selection.group.checkpoint();
        }
        Group {
            files: vec![Candidate {
                path: self.path.clone(),
                stamp: self.expected,
                generation: None,
            }],
            index: None,
        }
        .checkpoint()
    }

    // A late scan can be waiting on PostgreSQL while another version wins.
    // Compare the selected path again while holding the session lock.
    pub(super) async fn verify_selection(&self) -> Result<()> {
        let Some(selection) = self.selection.clone() else {
            return Ok(());
        };
        let selected = self.path.clone();
        spawn_blocking(move || -> Result<()> {
            let Selection { root, id, group } = selection;
            let now = list(&root)?
                .remove(&id)
                .context("Missing fixture version")?;
            ensure!(
                now.files.len() == group.files.len()
                    && now.files.iter().zip(&group.files).all(|(a, b)| a == b
                        || (a.path == selected
                            && b.path == selected
                            && a.stamp.0 == b.stamp.0
                            && a.stamp.1 == b.stamp.1
                            && a.stamp.2 > b.stamp.2)),
                "Changed version set"
            );
            if now.index.is_some() && now.index == group.index {
                return Ok(());
            }
            let logical = Uuid::parse_str(
                id.strip_prefix("fiction-exec-")
                    .context("Unknown native fixture")?,
            )?;
            ensure!(
                now.active(&root, logical)?.path == selected,
                "Inactive version"
            );
            Ok(())
        })
        .await?
    }

    // Check inherited bytes separately from the active file cursor. On
    // restart that cursor still describes the exact file reported by Codex.
    pub(super) async fn prepare(
        &self,
        session: &Session<'_>,
        tx: &tokio_postgres::Transaction<'_>,
        state: &mut super::Cursor,
        active: ExecFixture<'_>,
        at: DateTime<Utc>,
        prior: Option<Option<&str>>,
    ) -> Result<()> {
        let selection = self.selection.as_ref().context("Missing native route")?;
        let descriptor = |candidate: Candidate| {
            let root = selection.root.clone();
            spawn_blocking(move || open(&root, candidate.path, candidate.stamp))
        };
        if let Some(previous) = prior
            && state.offset > 0
        {
            let id = previous.map(Uuid::parse_str).transpose()?;
            let old = selection
                .group
                .files
                .iter()
                .find(|p| p.generation == id)
                .context("Previous native version unavailable")?;
            let (mut file, _) = descriptor(old.clone()).await??;
            let check = super::hash_prefix(&mut file.reader, state.offset)
                .await?
                .finalize();
            ensure!(
                state.digest.as_deref() == Some(check.as_slice()),
                "Changed native checkpoint"
            );
        }
        let mut aggregate = Sha256::new();
        for prefix in &self.prefixes {
            let (mut file, _) = descriptor(prefix.file.clone()).await??;
            let n = usize::try_from(prefix.cut.end_byte_offset)?;
            let digest = if prior.is_some() {
                state.rewind();
                let inherited = prefix.route.inherited;
                let fixture = ExecFixture {
                    generation: prefix.file.generation,
                    inherited,
                    ..active
                };
                let start = inherited
                    .or_else(|| fixture.fork.and_then(|f| f.base))
                    .map_or(0, |base| base.end_ordinal_exclusive);
                state.edit.ordinal = Some(start.checked_add(1).context("Invalid prefix")?);
                let hash = session
                    .reconcile(tx, state, &mut file.reader, n, at, Some(fixture))
                    .await?;
                ensure!(
                    state.offset == n
                        && !state.partial
                        && state.active_turn.is_none()
                        && state.edit.ordinal == Some(prefix.cut.end_ordinal_exclusive),
                    "Invalid inherited boundary"
                );
                hash
            } else {
                super::hash_prefix(&mut file.reader, n).await?
            };
            aggregate.update(prefix.cut.thread_id.as_bytes());
            aggregate.update(prefix.cut.end_byte_offset.to_be_bytes());
            aggregate.update(digest.finalize());
        }
        let digest = aggregate.finalize();
        if prior.is_some() {
            state.rewind();
            state.edit.digest = Some(digest.to_vec());
            session.park_cut(tx, &mut state.edit, at).await?;
        } else {
            ensure!(
                state.edit.digest.as_deref() == Some(digest.as_slice()),
                "Changed inherited bytes"
            );
        }
        Ok(())
    }

    pub(super) fn len(&self) -> u64 {
        self.expected.2
    }

    async fn version(&self, prior: Stamp) -> Result<Stamp> {
        let file = check_version(&self.reader.get_ref().metadata().await?, prior)?;
        check_version(&tokio::fs::symlink_metadata(&self.path).await?, file)
    }

    pub(super) async fn verify_append(&mut self, observed: Sha256) -> Result<bool> {
        let latest = self.version(self.expected).await?;
        if latest == self.expected {
            return Ok(false);
        }
        // Size alone cannot distinguish a pure append from an edit plus an
        // append. Re-read exactly the observed bytes on the same descriptor.
        let len = usize::try_from(self.len())?;
        self.reader.rewind().await?;
        let checked = super::hash_prefix(&mut self.reader, len).await?;
        ensure!(
            checked.finalize() == observed.finalize(),
            "Fixture prefix changed during scan"
        );
        self.version(latest).await?;
        Ok(true)
    }
}

fn open(root: &Path, path: PathBuf, expected: Stamp) -> Result<(Fixture, Vec<u8>)> {
    private_tree(root)?;
    for parent in path.ancestors().skip(1).take_while(|p| *p != root) {
        let meta = parent.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.mode() & 0o077 == 0,
            "Expected private fixture directories"
        );
    }
    check_version(&path.symlink_metadata()?, expected)?;
    let mut file = File::open(&path)?;
    check_version(&file.metadata()?, expected)?;
    // Scope comes from the header. Reconciliation reads the same descriptor
    // from byte zero and verifies its checkpoint under the session lock.
    let mut header = Vec::new();
    BufReader::new((&file).take(MAX_EVENT as u64 + 1)).read_until(b'\n', &mut header)?;
    ensure!(
        header.ends_with(b"\n") && header.len() <= MAX_EVENT,
        "Incomplete fixture header"
    );
    file.rewind()?;
    let reader = tokio::io::BufReader::with_capacity(MAX_EVENT, tokio::fs::File::from_std(file));
    Ok((
        Fixture {
            reader,
            path,
            expected,
            selection: None,
            prefixes: Vec::new(),
            fork: None,
            generation: None,
        },
        header,
    ))
}

fn select(root: PathBuf, id: String, group: Group) -> Result<(Fixture, Vec<u8>)> {
    private_tree(&root)?;
    let Some(session) = id.strip_prefix("fiction-exec-") else {
        ensure!(group.files.len() == 1, "No unique fixture");
        let candidate = &group.files[0];
        return open(&root, candidate.path.clone(), candidate.stamp);
    };
    let logical = Uuid::parse_str(session)?;
    let mut unique = HashSet::new();
    for candidate in &group.files {
        ensure!(
            unique.insert(candidate.generation.unwrap_or(logical))
                && candidate.generation != Some(logical),
            "Duplicate native version"
        );
    }
    let active = group.active(&root, logical)?;
    let (mut file, header) = open(&root, active.path.clone(), active.stamp)?;
    file.generation = active.generation;
    let route = exec_fixture::header(&header, session, file.generation.is_some())?;
    let mut edge = route.inherited;
    let mut seen = HashSet::from([file.generation.unwrap_or(logical)]);
    while let Some(cut) = edge {
        ensure!(seen.insert(cut.thread_id), "Cycle in version chain");
        let parent = group
            .files
            .iter()
            .find(|p| p.generation.unwrap_or(logical) == cut.thread_id)
            .context("Missing history prefix")?;
        ensure!(cut.end_byte_offset <= parent.stamp.2, "Shorter parent file");
        let (_, raw) = open(&root, parent.path.clone(), parent.stamp)?;
        let inherited = exec_fixture::header(&raw, session, parent.generation.is_some())?;
        ensure!(
            inherited.cwd == route.cwd
                && inherited
                    .inherited
                    .or_else(|| inherited.fork.and_then(|f| f.base))
                    .is_none_or(|b| b.end_ordinal_exclusive < cut.end_ordinal_exclusive),
            "Inconsistent history prefix"
        );
        edge = inherited.inherited;
        file.prefixes.push(Prefix {
            file: parent.clone(),
            cut,
            route: inherited,
        });
    }
    file.prefixes.reverse();
    // Preserve the fork boundary from the oldest file. An edit of a fork
    // cannot acquire its parent or a new scope through an edit header.
    file.fork = file.prefixes.first().map_or(route.fork, |p| p.route.fork);
    ensure!(
        route.matches_fork(file.fork)
            && file
                .prefixes
                .iter()
                .all(|p| p.route.matches_fork(file.fork)),
        "Inconsistent fork ancestry across native versions"
    );
    file.selection = Some(Selection { root, id, group });
    Ok((file, header))
}

async fn ingest(
    db: &Store,
    root: &Path,
    id: &str,
    file: Fixture,
    header: &[u8],
    at: DateTime<Utc>,
) -> Result<()> {
    // Validate the envelope before deriving a reading scope. Never trust
    // cwd as an input path or a user-supplied project name.
    if let Some(uuid) = id.strip_prefix("fiction-exec-") {
        let exec_fixture::Route { cwd, inherited, .. } =
            exec_fixture::header(header, uuid, file.generation.is_some())?;
        // These are fixed locations inside one disposable profile. Compare
        // exact names only. Never follow a directory supplied by a transcript.
        let project = [
            ("work", Some(ATLAS)),
            (
                "atlas-west",
                Some(FixtureProject {
                    id: "atlas-west",
                    name: "Atlas",
                }),
            ),
            (
                "lantern",
                Some(FixtureProject {
                    id: "lantern",
                    name: "Lantern",
                }),
            ),
            ("personal", None),
        ]
        .into_iter()
        .find(|(dir, _)| root.join(dir).to_str() == Some(cwd.as_str()))
        .context("Unknown fixture workspace")?
        .1;
        let scope = match project {
            Some(p) => format!("sim-{}", p.id),
            None => format!("sim-{id}"),
        };
        let session = Session {
            id,
            project: &scope,
            projectless: project.is_none(),
        };
        session
            .apply_source(
                db,
                Action::Follow(header, at),
                Some(ExecFixture {
                    id: uuid,
                    cwd: &cwd,
                    project,
                    fork: file.fork,
                    generation: file.generation,
                    inherited,
                }),
                Some(file),
            )
            .await?;
        return Ok(());
    }
    let projectless = transcript::parse(header, id, "/demo/Atlas", true, &mut None).is_err();
    if projectless {
        transcript::parse(header, id, "/demo/Personal", true, &mut None)?;
    }
    let personal = format!("sim-{id}");
    let session = Session {
        id,
        projectless,
        project: if projectless { &personal } else { "sim-atlas" },
    };
    session
        .apply_source(db, Action::Follow(header, at), None, Some(file))
        .await?;
    Ok(())
}

// Even a malformed header can identify a previously bound conversation by
// filename. An older follower must never reopen a gap after another follower
// has already accepted the repaired or longer file.
async fn hold_failed_version(
    db: &Store,
    id: &str,
    root: &Path,
    observed: &Group,
    routing: bool,
    at: DateTime<Utc>,
) -> Result<()> {
    let mut client = db.client().await?;
    let tx = client.transaction().await?;
    let bound = tx
        .query_opt(
            "SELECT 1 FROM gm.intake_sessions WHERE session_id=$1
         AND hook_mode IN ('hook','signal') AND NOT partial FOR UPDATE",
            &[&id],
        )
        .await?;
    if bound.is_some() {
        let path = root.to_owned();
        let mut groups = spawn_blocking(move || list(&path)).await??;
        if groups.remove(id).unwrap_or_default() == *observed {
            tx.execute(
                "UPDATE gm.intake_sessions SET partial=true, partial_since=$2,
                    routing_hold=$3 WHERE session_id=$1",
                &[&id, &at.date_naive(), &routing],
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn read_group(
    db: Store,
    root: PathBuf,
    id: String,
    group: Group,
    fixed: Option<DateTime<Utc>>,
) -> Result<(String, Group, bool)> {
    let base = root.clone();
    let key = id.clone();
    let candidates = group.clone();
    let read = spawn_blocking(move || select(base, key, candidates)).await?;
    let routing = id.starts_with("fiction-exec-") && read.is_err();
    let at = fixed.unwrap_or_else(Utc::now);
    let result = match read {
        Ok((file, header)) => ingest(&db, &root, &id, file, &header, at).await,
        Err(error) => Err(error),
    };
    if result.is_err() {
        let _ = hold_failed_version(&db, &id, &root, &group, routing, at).await;
    }
    Ok((id, group, result.is_ok()))
}

async fn scan(db: &Store, root: PathBuf, fixed: Option<DateTime<Utc>>) -> Result<()> {
    // A locked session can span multiple scans. Keep polling while it waits
    // and serialize versions of that conversation alone. Bound descriptor
    // usage and database work even during a large backlog.
    const READERS: usize = 4;
    let mut previous = HashMap::new();
    let mut known: HashSet<String> = db.client().await?.query(
        "SELECT session_id FROM gm.intake_sessions WHERE starts_with(session_id,'fiction-exec-')",
        &[],
    ).await?.into_iter().map(|row| row.get(0)).collect();
    let mut waiting = VecDeque::<(String, Group)>::new();
    let mut running = HashSet::new();
    let mut jobs = JoinSet::<Result<(String, Group, bool)>>::new();
    let mut failed = HashSet::new();
    let mut poll = interval(Duration::from_millis(150));
    poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = poll.tick() => {
                let path = root.clone();
                let mut files = spawn_blocking(move || list(&path)).await??;
                for id in &known {
                    files.entry(id.clone()).or_default();
                }
                previous.retain(|id, _| files.contains_key(id));
                failed.retain(|id| files.contains_key(id));
                files.retain(|id, group| !running.contains(id) && previous.get(id) != Some(group));
                // Preserve queue order but select the newest observed file.
                waiting.retain_mut(|(id, group)| match files.remove(id) {
                    Some(new) => { *group = new; true }
                    None => false,
                });
                waiting.extend(files);
            }
            Some(done) = jobs.join_next(), if !jobs.is_empty() => {
                let (id, group, accepted) = done??;
                running.remove(&id);
                if accepted {
                    failed.remove(&id);
                    if id.starts_with("fiction-exec-") {
                        known.insert(id.clone());
                    }
                    previous.insert(id, group);
                } else {
                    if failed.is_empty() {
                        eprintln!("A fictional transcript is incomplete or unavailable. Retrying.");
                    }
                    failed.insert(id);
                }
            }
        }
        while jobs.len() < READERS
            && let Some((id, group)) = waiting.pop_front()
        {
            previous.remove(&id);
            running.insert(id.clone());
            jobs.spawn(read_group(db.clone(), root.clone(), id, group, fixed));
        }
    }
}

pub async fn follow_fixtures(db: &Store, at: Option<DateTime<Utc>>) -> Result<()> {
    let settings = db
        .client()
        .await?
        .query_one(
            "SELECT current_setting('unix_socket_directories'),current_database()::text",
            &[],
        )
        .await?;
    let root = folder(settings.try_get(0)?, settings.try_get(1)?)?;
    tokio::select! {
        result = scan(db,root,at) => result,
        _ = db.worker() => Ok(()),
        stopped = tokio::signal::ctrl_c() => Ok(stopped?),
    }
}
