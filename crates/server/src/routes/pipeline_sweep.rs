//! `POST /pipeline/sweep`: runs the pipeline sweep now, as the 5 minute timer does, and reports
//! what it did. The sweep never reads or sends content, so the reply holds counts only.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use utoipa::ToSchema;

use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SweepView {
    /// Broken chains that got their next step queued.
    pub repaired_chains: u64,
    /// Extraction reruns the transcript-hash migration recorded, now queued.
    pub extraction_reruns_queued: u64,
    /// Title calls made again for untitled meetings.
    pub titles_retried: u64,
    /// Google Calendar accounts whose pull succeeded.
    pub calendar_accounts_pulled: u64,
}

/// Run the pipeline sweep once, waiting for a sweep already running.
#[utoipa::path(
    post,
    path = "/pipeline/sweep",
    tag = "jobs",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "What the sweep did", body = SweepView),
        (status = 401, description = "No token, or an unknown one", body = ApiError),
        (status = 403, description = "The token has no device scope", body = ApiError),
    )
)]
pub async fn pipeline_sweep(State(app): State<AppState>) -> Result<Json<SweepView>, ApiError> {
    // Its own task: a caller that hangs up must not cut a calendar pull, a title call or a
    // purge between two await points.
    let sweep = Arc::clone(&app.pipeline_sweep);
    let counts = tokio::spawn(async move { sweep.sweep_once().await })
        .await
        .map_err(|join_error| {
            log_sweep_task_failed(&join_error);
            ApiError::new(
                ErrorCode::Internal,
                "The sweep stopped. The server log has the kind.",
            )
        })?;
    Ok(Json(SweepView {
        repaired_chains: counts.repaired_chains,
        extraction_reruns_queued: counts.extraction_reruns_queued,
        titles_retried: counts.titles_retried,
        calendar_accounts_pulled: counts.calendar_accounts_pulled,
    }))
}

// One macro per function: with tracing's `log` feature each macro adds enough branches to push
// a function holding two over the cognitive complexity cap.
fn log_sweep_task_failed(join_error: &tokio::task::JoinError) {
    tracing::error!(
        error.kind = "pipeline_sweep.task_failed",
        is_panic = join_error.is_panic(),
        "pipeline sweep task did not finish"
    );
}
