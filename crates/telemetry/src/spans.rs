//! Spans with the keys the trace rule reads, so callers never spell them. Enter one with
//! `.in_scope(..)` or `.instrument(..)`; every line inside carries its fields.

use tracing::Span;

use crate::trace::TraceId;

/// A call: every line inside joins the trace derived from `call_id`, in every process.
#[must_use]
pub fn call_span(call_id: &str) -> Span {
    tracing::info_span!("call", call.id = call_id)
}

/// A pipeline run on one meeting and one input revision: its own trace. A rerun on a new
/// revision is a new trace.
#[must_use]
pub fn pipeline_run_span(meeting_id: &str, input_revision: &str) -> Span {
    tracing::info_span!(
        "pipeline_run",
        meeting.id = meeting_id,
        input.revision = input_revision
    )
}

/// One attempt of a job. It joins the trace of the span it runs in, if any.
#[must_use]
pub fn job_attempt_span(job_id: &str, job_kind: &'static str, attempt: u32) -> Span {
    tracing::info_span!(
        "job_attempt",
        job.id = job_id,
        job.kind = job_kind,
        job.attempt = attempt
    )
}

/// One HTTP request. `route` is the route template, such as `/observations/{id}`, never the
/// path with ids in it. Record the status with
/// `span.record("http.response.status_code", status)`. `inbound` is the trace of the request's
/// `traceparent` header ([`TraceId::from_traceparent`]); the span joins it.
#[must_use]
pub fn http_request_span(
    method: &'static str,
    route: &'static str,
    inbound: Option<TraceId>,
) -> Span {
    tracing::info_span!(
        "http_request",
        trace.id = inbound.map(tracing::field::display),
        http.request.method = method,
        http.route = route,
        http.response.status_code = tracing::field::Empty
    )
}
