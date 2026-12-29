use std::borrow::Cow;
use std::collections::HashSet;
use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::Instant;
use tokio::task::{JoinHandle, JoinSet};
use tokio_postgres::{Client, Config, Error, NoTls};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const GATE: &str = "SELECT pg_advisory_lock_shared(27182027::bigint)";

fn cpu_ns() -> u64 {
    let mut stamp = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: stamp is writable for the duration of the POSIX clock call.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut stamp) };
    assert_eq!(rc, 0);
    stamp.tv_sec as u64 * 1_000_000_000 + stamp.tv_nsec as u64
}

struct Input {
    values: [i32; 5],
    payload: String,
}

fn select_segments(payload: &str) -> Result<String> {
    #[derive(serde::Serialize)]
    struct Segment<'a> {
        speaker: &'a str,
        text: &'a str,
    }

    let doc: serde_json::Value = serde_json::from_str(payload).map_err(|_| "invalid JSON")?;
    let segments = doc["segments"].as_array().ok_or("missing segments")?;
    let mut selected = Vec::with_capacity(segments.len());
    for item in segments {
        if item["confidence"].as_u64().is_some_and(|v| v >= 80)
            && item["withdrawn"].as_bool() == Some(false)
        {
            selected.push(Segment {
                speaker: item["speaker"].as_str().ok_or("invalid speaker")?,
                text: item["text"].as_str().ok_or("invalid text")?,
            });
        }
    }
    Ok(serde_json::to_string(&selected)?)
}

// Sensitivity run only. Borrow strings where possible and skip allocating a JSON tree.
fn typed_segments(payload: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Transcript<'a> {
        #[serde(borrow)]
        segments: Vec<Segment<'a>>,
    }
    #[derive(serde::Deserialize, serde::Serialize)]
    struct Segment<'a> {
        #[serde(borrow)]
        speaker: Cow<'a, str>,
        #[serde(borrow)]
        text: Cow<'a, str>,
        #[serde(skip_serializing)]
        confidence: u8,
        #[serde(skip_serializing)]
        withdrawn: bool,
    }
    let mut doc: Transcript = serde_json::from_str(payload)?;
    doc.segments.retain(|s| s.confidence >= 80 && !s.withdrawn);
    Ok(serde_json::to_string(&doc.segments)?)
}

fn load(id: i32, data: &str) -> Result<Vec<Input>> {
    let mut inputs = Vec::new();
    for (index, line) in data.lines().enumerate() {
        let invalid = || format!("worker {id}: malformed input at line {}", index + 1);
        let mut fields = line.splitn(6, '\t');
        let mut values = [0; 5];
        for value in &mut values {
            *value = fields
                .next()
                .ok_or_else(invalid)?
                .parse()
                .map_err(|_| invalid())?;
        }
        let payload = fields.next().ok_or_else(invalid)?;
        if values[0] != id || payload.is_empty() {
            return Err(invalid().into());
        }
        inputs.push(Input {
            values,
            payload: payload.to_owned(),
        });
    }
    if inputs.is_empty() {
        return Err(format!("worker {id}: empty input").into());
    }
    Ok(inputs)
}

// Retain the sessions and preloaded rows until the slowest worker finishes.
// Keep teardown and timing file I/O outside the measurement.
struct Finished {
    id: i32,
    cpu: (u64, u64),
    timings: Vec<(u64, u64)>,
    client: Client,
    driver: JoinHandle<std::result::Result<(), Error>>,
    _inputs: Vec<Input>,
    statement: tokio_postgres::Statement,
}

fn db_error(id: i32, stage: &str, e: Error) -> String {
    let code = e.code().map_or("client or transport", |s| s.code());
    format!("worker {id}: {stage} failed ({code})")
}

async fn run(
    id: i32,
    mut config: Config,
    sql: String,
    inputs: Vec<Input>,
    origin: Instant,
    transform: Option<fn(&str) -> Result<String>>,
) -> Result<Finished> {
    config.application_name(format!("gm27-rust-{id}"));
    let (client, connection) = config
        .connect(NoTls)
        .await
        .map_err(|e| db_error(id, "connect", e))?;
    let driver = tokio::spawn(connection);
    let statement = client
        .prepare(&sql)
        .await
        .map_err(|e| db_error(id, "prepare", e))?;
    // Complete preparation before waiting on the start gate.
    client.batch_execute("SELECT 1").await?;
    let mut timings = Vec::with_capacity(inputs.len());
    client
        .batch_execute(GATE)
        .await
        .map_err(|e| db_error(id, "barrier", e))?;

    let cpu0 = cpu_ns();
    for input in &inputs {
        let [writer, seq, source, rev, key] = &input.values;
        let start = origin.elapsed().as_nanos() as u64;
        let transformed;
        let payload = if let Some(project) = transform {
            transformed = project(&input.payload)?;
            &transformed
        } else {
            &input.payload
        };
        let answer = client
            .query_one(&statement, &[writer, seq, source, rev, key, payload])
            .await;
        let end = origin.elapsed().as_nanos() as u64;
        let row = answer.map_err(|e| db_error(id, "write", e))?;
        if row
            .try_get::<_, i32>(0)
            .map_err(|e| db_error(id, "response", e))?
            != 1
        {
            return Err(format!("worker {id}: expected 1 from write").into());
        }
        timings.push((start, end));
    }
    Ok(Finished {
        id,
        cpu: (cpu0, cpu_ns()),
        timings,
        client,
        driver,
        _inputs: inputs,
        statement,
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let dir = PathBuf::from(env::var("BENCH_DIR")?);
    let socket = PathBuf::from(env::var("PGHOST")?);
    if !socket.is_absolute() || !dir.is_absolute() || env::var("BENCH_LANG")? != "rust" {
        return Err(
            "expected absolute PGHOST socket directory, absolute BENCH_DIR and BENCH_LANG=rust"
                .into(),
        );
    }
    let mut config = Config::new();
    config
        .host_path(socket)
        .port(env::var("PGPORT")?.parse()?)
        .user(env::var("PGUSER")?)
        .dbname(env::var("PGDATABASE")?);
    let sql = fs::read_to_string(dir.join("write.sql"))?;
    let transform: Option<fn(&str) -> Result<String>> =
        if env::var("BENCH_TRANSFORM").as_deref() != Ok("1") {
            None
        } else if env::var("BENCH_RUST_JSON").as_deref() == Ok("typed") {
            Some(typed_segments)
        } else {
            Some(select_segments)
        };
    let mut ids = HashSet::new();
    let mut tasks = JoinSet::new();
    let origin = Instant::now();
    for token in env::var("BENCH_WORKERS")?.split(',') {
        let id: i32 = token.parse()?;
        if id < 0 || !ids.insert(id) {
            return Err("expected unique nonnegative worker IDs".into());
        }
        let inputs = load(id, &fs::read_to_string(dir.join(format!("{id}.tsv")))?)?;
        tasks.spawn(run(
            id,
            config.clone(),
            sql.clone(),
            inputs,
            origin,
            transform,
        ));
    }
    let mut finished = Vec::new();
    while let Some(result) = tasks.join_next().await {
        finished.push(result??);
    }
    for worker in finished {
        drop(worker.statement);
        drop(worker.client);
        worker
            .driver
            .await?
            .map_err(|e| db_error(worker.id, "disconnect", e))?;
        fs::write(
            dir.join(format!("{}.cpu", worker.id)),
            format!("{} {}", worker.cpu.0, worker.cpu.1),
        )?;
        let path = dir.join(format!("{}.timings.tsv", worker.id));
        let mut out = BufWriter::new(File::create(path)?);
        for (start, end) in worker.timings {
            writeln!(out, "{start}\t{end}")?;
        }
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_projects_in_input_order() {
        let source = r#"{"segments":[
            {"speaker":"Zoë","text":"KEEP","confidence":80,"withdrawn":false},
            {"speaker":"Ada","text":"low","confidence":79,"withdrawn":false},
            {"speaker":"Ada","text":"withdrawn","confidence":99,"withdrawn":true},
            {"speaker":"Ada","text":"B","confidence":100,"withdrawn":false},
            {"speaker":"Zoë","text":"KEEP","confidence":80,"withdrawn":false}
        ]}"#;
        assert_eq!(
            select_segments(source).unwrap(),
            r#"[{"speaker":"Zoë","text":"KEEP"},{"speaker":"Ada","text":"B"},{"speaker":"Zoë","text":"KEEP"}]"#
        );
        assert_eq!(select_segments(r#"{"segments":[]}"#).unwrap(), "[]");
        assert_eq!(
            typed_segments(source).unwrap(),
            select_segments(source).unwrap()
        );
        let escaped = r#"{"segments":[{"speaker":"Zoë","text":"a \"quote\"","confidence":80,"withdrawn":false}]}"#;
        assert_eq!(
            typed_segments(escaped).unwrap(),
            select_segments(escaped).unwrap()
        );
    }

    #[test]
    fn keeps_text_and_parameter_order() {
        let data = "7\t8\t9\t10\t11\t{\"name\": \"Zoë\"}\n";
        let rows = load(7, data).unwrap();
        assert_eq!(rows[0].values, [7, 8, 9, 10, 11]);
        assert_eq!(rows[0].payload, r#"{"name": "Zoë"}"#);
        assert!(load(6, data).is_err());
        assert!(load(7, "").is_err());
        assert!(load(7, "7\t8\t9\t10\t11").is_err());
    }
}
