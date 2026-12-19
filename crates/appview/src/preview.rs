//! Preview explicitly submitted prose, without caching drafts or serving worker diagnostics.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use chrono::{DateTime, Datelike as _, Utc};
use motet_lexicons::at_motet_pilot_previewpost::{NSID, PreviewPostInput};
use motet_render::job::{Job, Limits, Prose};
use motet_render::supervisor::Supervisor;
use motet_xrpc::server::{Input, Service};
use motet_xrpc::{Access, Caller, Kind, Method, XrpcError};
use tokio::sync::Semaphore;

use crate::api::State;

const PREVIEW: Method = Method {
    nsid: NSID,
    kind: Kind::Procedure,
    access: Access::AppviewSession,
    max_body: Limits::MAX_INPUT_BYTES,
};

pub(crate) fn register(service: Service<Arc<State>>, worker: PathBuf) -> Service<Arc<State>> {
    // Never queue a backlog of compiler processes or compete with the whole API budget.
    let capacity = Arc::new(Semaphore::new(1));
    let supervisor = Supervisor::new(worker, None);
    service.method(PREVIEW, move |_, caller, input| {
        let capacity = Arc::clone(&capacity);
        let supervisor = supervisor.clone();
        async move {
            if !matches!(caller, Caller::AppviewSession { .. }) {
                return Err(XrpcError::AuthRequired);
            }
            let _slot = capacity.try_acquire().map_err(|_| unavailable())?;
            preview(&supervisor, input).await
        }
    })
}

fn unavailable() -> XrpcError {
    XrpcError::Protocol {
        status: StatusCode::SERVICE_UNAVAILABLE,
        name: "Unavailable",
        message: "Preview unavailable. Your source is unchanged.".into(),
    }
}

fn invalid() -> XrpcError {
    XrpcError::InvalidRequest("Invalid preview request.".into())
}

async fn preview(supervisor: &Supervisor, input: Input) -> Result<Response, XrpcError> {
    let request: PreviewPostInput = serde_json::from_slice(&input.body).map_err(|_| invalid())?;
    if !input.params.is_empty() || !request.extra.is_empty() || request.source.len() > Limits::CEILING.max_source_bytes
    {
        return Err(invalid());
    }
    let date = match request.created_at {
        Some(stamp) => DateTime::parse_from_rfc3339(&stamp)
            .map_err(|_| invalid())?
            .date_naive(),
        None => Utc::now().date_naive(),
    };
    let job = Job {
        source: request.source,
        date: (
            date.year(),
            u8::try_from(date.month()).map_err(|_| invalid())?,
            u8::try_from(date.day()).map_err(|_| invalid())?,
        ),
        limits: Limits {
            max_output_bytes: Prose::MAX_BYTES,
            ..Limits::CEILING
        },
    };
    let prose = supervisor
        .render_prose(&job)
        .await
        .map_err(|_| unavailable())?
        .map_err(|failure| {
            if failure.is_deterministic() {
                XrpcError::Protocol {
                    status: StatusCode::BAD_REQUEST,
                    name: "InvalidSource",
                    message: "This text cannot be shown in a prose preview.".into(),
                }
            } else {
                unavailable()
            }
        })?;
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(prose)).into_response())
}
