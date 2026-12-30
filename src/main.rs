use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use clap::{Parser, Subcommand, ValueEnum};
use greg_memory::{
    demo, handoff,
    intake::{self, Action, Session},
    mcp,
    model::{Capture, Lens},
    store::{self, Store},
    web,
};
use serde_json::json;
use std::io::Read;

#[derive(Parser)]
#[command(
    version,
    about = "Fictional local memory lab. Run through ./scripts/lab gm."
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Initialize this local lab's schema.
    Init,
    /// Start the loopback workspace and background worker.
    Serve {
        #[arg(long, default_value_t = 7717)]
        port: u16,
    },
    /// Read one JSON envelope from stdin. Return as soon as it is durable.
    Capture,
    /// Follow the fixed fictional fixture directory of a disposable test database.
    FollowFixtures {
        /// Pin the receipt time for a replay. Otherwise observe each read in UTC.
        #[arg(long)]
        at: Option<DateTime<Utc>>,
    },
    /// Exercise fictional Codex events or recover a transcript supplied on stdin.
    Intake {
        #[arg(value_enum)]
        action: IntakeCommand,
        #[arg(long)]
        project: String,
        #[arg(long)]
        session: String,
        #[arg(long)]
        no_project: bool,
        /// Return an empty object on successful hook input. Inspect status separately.
        #[arg(long)]
        hook_output: bool,
        /// Fictional receipt time (UTC) for hook, signal, sync or resume.
        #[arg(long)]
        at: Option<DateTime<Utc>>,
        /// For forget, park the whole fictional turn without deleting it.
        #[arg(long)]
        source_id: Option<String>,
    },
    /// Work through the queue. With no flags, continue until stopped.
    Worker {
        #[arg(long, conflicts_with = "drain")]
        once: bool,
        #[arg(long)]
        drain: bool,
    },
    /// Queue a fictional conversation in a new project.
    Demo { scenario: String },
    /// List available fictional projects.
    Projects,
    /// Read all personal work, optionally narrowed to one project.
    Recall {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        as_of: Option<NaiveDate>,
        #[arg(long)]
        known_by: Option<NaiveDate>,
    },
    /// Permanently hide every revision of a fictional source from recall.
    Revoke {
        #[arg(long)]
        project: String,
        #[arg(long)]
        source_id: String,
    },
    /// Park a memory outside ordinary recall without deleting it.
    Forget {
        #[arg(long)]
        project: String,
        #[arg(long)]
        source_id: String,
    },
    /// Resume considering a dormant memory. Later decisions still apply.
    Restore {
        #[arg(long)]
        project: String,
        #[arg(long)]
        source_id: String,
    },
    /// Revisit a specific topic or citation, including past and dormant claims.
    Trace {
        #[arg(long)]
        project: Option<String>,
        #[arg(
            long,
            required_unless_present_any = ["source_id","words"],
            conflicts_with_all = ["source_id","words"]
        )]
        query: Option<String>,
        /// Look for forms of English words together in one original sentence.
        #[arg(long, conflicts_with = "source_id")]
        words: Option<String>,
        #[arg(long, requires = "project")]
        source_id: Option<String>,
        /// Follow a specific revision even if it falls outside the first page.
        #[arg(long, requires = "source_id", conflicts_with = "cursor")]
        revision: Option<i32>,
        /// Continue a trace using next_cursor and the same filters.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Find unfinished tasks and recheck their dependencies without writing.
    ReviewWork {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Connect an agent via MCP over stdio. Optionally bind one project.
    Mcp {
        #[arg(long)]
        project: Option<String>,
        /// Allow screened fictional assistant replies in this session.
        #[arg(long)]
        allow_write: bool,
    },
    /// Save a fictional task dependent on one or more recall keys.
    Plan {
        #[arg(long)]
        project: String,
        #[arg(long)]
        task: String,
        #[arg(long, value_delimiter = ',', required = true)]
        depends: Vec<String>,
        #[arg(long, value_delimiter = ',', required = true)]
        steps: Vec<String>,
        /// Replace a reviewed plan in this project, keeping only its unfinished steps.
        #[arg(long)]
        supersedes: Option<String>,
    },
    /// Inspect completed steps and recheck the evidence before continuing.
    Resume {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        task: String,
    },
    /// Record one lab step. Does not perform any external action.
    Complete {
        #[arg(long)]
        project: String,
        #[arg(long)]
        task: String,
        #[arg(long)]
        step: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum IntakeCommand {
    /// Compatibility alias for a metadata-only signal.
    Hook,
    /// Record only turn metadata until the original transcript is available.
    Signal,
    Sync,
    Pause,
    Resume,
    Forget,
    Status,
}

#[tokio::main(worker_threads = 4)]
async fn main() -> Result<()> {
    let args = Args::parse();
    let db = Store::connect().await?;
    let response = match args.command {
        Command::Init => {
            db.init().await?;
            json!({"initialized":true})
        }
        Command::Serve { port } => return web::serve(db, port).await,
        Command::FollowFixtures { at } => return intake::follow_fixtures(&db, at).await,
        Command::Intake {
            action,
            project,
            session,
            no_project,
            hook_output,
            at,
            source_id,
        } => {
            use IntakeCommand::*;
            let stream = Session {
                project: &project,
                id: &session,
                projectless: no_project,
            };
            ensure!(
                source_id.is_some() == matches!(action, Forget),
                "Use --source-id only with forget"
            );
            ensure!(
                !hook_output || matches!(action, Hook | Signal),
                "Use --hook-output only with hook or signal"
            );
            ensure!(
                at.is_some() == matches!(action, Hook | Signal | Sync | Resume),
                "Supply --at for hook, signal, sync and resume only"
            );
            let mut bytes = Vec::new();
            if at.is_some() {
                let limit = if matches!(action, Hook | Signal) {
                    intake::MAX_EVENT
                } else {
                    intake::MAX_SNAPSHOT
                };
                std::io::stdin()
                    .take((limit + 1) as u64)
                    .read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= limit, "Fictional input too large");
            }
            let command = match action {
                Hook => Action::Hook(&bytes, at.context("Missing --at")?),
                Signal => Action::Signal(&bytes, at.context("Missing --at")?),
                Sync => Action::Sync(&bytes, at.context("Missing --at")?),
                Resume => Action::Resume(&bytes, at.context("Missing --at")?),
                Pause => Action::Pause,
                Forget => {
                    Action::Forget(source_id.as_deref().context("Provide a source to forget")?)
                }
                Status => Action::Status,
            };
            let receipt = stream.apply(&db, command).await?;
            if hook_output {
                json!({})
            } else {
                json!(receipt)
            }
        }
        Command::Capture => {
            let mut bytes = Vec::new();
            std::io::stdin().take(65537).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 65536, "Limit input to 64 KiB");
            let input: Capture = serde_json::from_slice(&bytes)?;
            json!(db.capture(input).await?)
        }
        Command::Worker { once, drain } => {
            if once {
                json!({"processed":usize::from(db.process_one().await?)})
            } else if drain {
                json!({"processed":db.drain().await?})
            } else {
                tokio::select! { _=db.worker()=>(),_=tokio::signal::ctrl_c()=>() }
                return Ok(());
            }
        }
        Command::Projects => json!({"projects":db.projects().await?}),
        Command::ReviewWork { project, cursor } => json!(
            db.review_work(project.as_deref(), cursor.as_deref())
                .await?
        ),
        Command::Forget { project, source_id } => {
            json!({"forgotten":true,"changed":db.forget(&project,&source_id).await?})
        }
        Command::Restore { project, source_id } => {
            json!({"restored":true,"changed":db.restore(&project,&source_id).await?})
        }
        Command::Trace {
            project,
            query,
            words,
            source_id,
            revision,
            cursor,
        } => {
            db.trace_page(&greg_memory::TraceRequest {
                project,
                query,
                words,
                source_id,
                revision,
                cursor,
            })
            .await?
        }
        Command::Plan {
            project,
            task,
            depends,
            steps,
            supersedes,
        } => json!(
            db.plan_with_predecessor(&project, &task, &depends, &steps, supersedes.as_deref())
                .await?
        ),
        Command::Resume { project, task } => match project {
            Some(id) => json!(db.resume(&id, &task).await?),
            None => match db.resume_all(&task).await?.as_slice() {
                [] => return Err(store::LabError::NoTask.into()),
                [one] => json!(one),
                projects => handoff::ambiguous_task(&task, projects),
            },
        },
        Command::Complete {
            project,
            task,
            step,
        } => json!({"recorded":db.complete(&project,&task,&step).await?}),
        Command::Demo { scenario } => json!({"project":demo::create(&db,&scenario).await?}),
        Command::Recall {
            project,
            as_of,
            known_by,
        } => {
            db.recall_view(project.as_deref(), Lens { as_of, known_by })
                .await?
        }
        Command::Revoke { project, source_id } => {
            json!({"revoked":db.revoke(&project,&source_id).await?})
        }
        Command::Mcp {
            project,
            allow_write,
        } => {
            if let Some(id) = &project {
                store::valid_id(id)?;
                ensure!(
                    !allow_write || !id.starts_with("sim-"),
                    "Projects starting with sim- reserve writes for transcript intake. Omit --allow-write to connect read-only."
                );
                ensure!(
                    !allow_write || !store::projectless_group(id),
                    "Conversation groups can only be bound for reading. To save a projectless reply, omit --project and pass null as the write_memory project."
                );
            }
            return mcp::serve(db, project, allow_write).await;
        }
    };
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}
