//! Loopback UI for one trusted local operator. No account system, deployment or real capture.
use crate::{
    demo,
    model::{Capture, Lens},
    store::{LabError, Store},
};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State, rejection::JsonRejection},
    http::{Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::Ipv4Addr;

struct ApiError(StatusCode, String);
type Reply = Result<Json<Value>, ApiError>;
type Body<T> = Result<Json<T>, JsonRejection>;

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        if let Some(lab) = error.downcast_ref::<LabError>() {
            let code = match lab {
                LabError::Invalid(_) => StatusCode::BAD_REQUEST,
                LabError::Conflict(_) => StatusCode::CONFLICT,
                LabError::Unavailable | LabError::NoTask => StatusCode::NOT_FOUND,
            };
            Self(code, lab.to_string())
        } else {
            Self(
                StatusCode::SERVICE_UNAVAILABLE,
                "The local memory service is unavailable. Check the lab and retry.".into(),
            )
        }
    }
}
impl From<JsonRejection> for ApiError {
    fn from(e: JsonRejection) -> Self {
        Self(
            e.status(),
            "Check the message fields, dates and request size.".into(),
        )
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    project: Option<String>,
    as_of: Option<NaiveDate>,
    known_by: Option<NaiveDate>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Demo {
    scenario: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceCommand {
    project: String,
    source_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trace {
    project: Option<String>,
    query: Option<String>,
    source_id: Option<String>,
}

async fn projects(State(db): State<Store>) -> Reply {
    Ok(Json(json!({"projects":db.projects().await?})))
}
async fn start_project(State(db): State<Store>, input: Body<Demo>) -> Reply {
    let project = demo::create(&db, &input?.0.scenario).await?;
    Ok(Json(json!({"project":project})))
}
async fn capture(State(db): State<Store>, input: Body<Capture>) -> Reply {
    let receipt = db.capture(input?.0).await?;
    Ok(Json(json!(receipt)))
}
async fn recall(State(db): State<Store>, input: Body<Read>) -> Reply {
    let Read {
        project,
        as_of,
        known_by,
    } = input?.0;
    Ok(Json(
        db.recall_view(project.as_deref(), Lens { as_of, known_by })
            .await?,
    ))
}
async fn trace(State(db): State<Store>, input: Body<Trace>) -> Reply {
    let Trace {
        project,
        query,
        source_id,
    } = input?.0;
    Ok(Json(
        db.trace_memory(project.as_deref(), query.as_deref(), source_id.as_deref())
            .await?,
    ))
}
async fn forget(State(db): State<Store>, input: Body<SourceCommand>) -> Reply {
    let SourceCommand { project, source_id } = input?.0;
    Ok(Json(
        json!({"changed":db.forget(&project, &source_id).await?}),
    ))
}
async fn restore(State(db): State<Store>, input: Body<SourceCommand>) -> Reply {
    let SourceCommand { project, source_id } = input?.0;
    Ok(Json(
        json!({"changed":db.restore(&project, &source_id).await?}),
    ))
}
async fn revoke(State(db): State<Store>, input: Body<SourceCommand>) -> Reply {
    let SourceCommand { project, source_id } = input?.0;
    if !db.revoke(&project, &source_id).await? {
        return Err(anyhow::Error::from(LabError::Unavailable).into());
    }
    Ok(Json(json!({"revoked":true})))
}

async fn local_only(State(port): State<u16>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|s| s.to_str().ok())
        .unwrap_or_default();
    let origin = format!("http://{host}");
    let valid = (host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}"))
        && headers
            .get(header::ORIGIN)
            .is_none_or(|h| h.as_bytes() == origin.as_bytes())
        && (request.method() != Method::POST || headers.get("x-gm-lab").is_some_and(|h| h == "1"));
    let mut response = if valid {
        next.run(request).await
    } else {
        ApiError(StatusCode::FORBIDDEN, "Open the local lab directly.".into()).into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; base-uri 'none'; frame-ancestors 'none'; object-src 'none'; form-action 'self'".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(
        "cross-origin-resource-policy",
        "same-origin".parse().unwrap(),
    );
    response
}

pub async fn serve(db: Store, port: u16) -> Result<()> {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let addr = listener.local_addr()?;
    let app = Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/style.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route("/api/projects", get(projects))
        .route(
            "/api/scenarios",
            get(|| async { Json(json!({"scenarios":demo::SCENARIOS})) }),
        )
        .route("/api/demo", post(start_project))
        .route("/api/capture", post(capture))
        .route("/api/recall", post(recall))
        .route("/api/trace", post(trace))
        .route("/api/forget", post(forget))
        .route("/api/restore", post(restore))
        .route("/api/revoke", post(revoke))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(addr.port(), local_only))
        .with_state(db.clone());
    let task = tokio::spawn(async move { db.worker().await });
    eprintln!("Fictional memory lab listening on http://{addr}");
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    task.abort();
    result?;
    Ok(())
}
