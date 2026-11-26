//! The lifefs API server: bearer tokens with scopes, the observation upload and the call book,
//! call and source reads, search, `/health`, the `OpenAPI` document, the idle call sweeper, the
//! job worker with the meeting steps and the pipeline sweep. Storage is behind
//! [`store_port::ServerStore`] and [`call_port::CallStore`].

pub mod access;
pub mod agent_health;
pub mod api_error;
pub mod app;
mod app_tokens;
pub mod ask;
pub mod audio_intake;
pub mod bearer;
pub mod call_intake;
pub mod call_port;
pub mod call_sweeper;
mod database;
mod drive_stream;
mod google_client_change;
pub mod guard;
pub mod job_port;
pub mod lease_sweeper;
pub mod library_port;
pub mod mcp;
pub mod media;
pub mod meeting_purge;
pub mod meeting_steps;
pub mod pipeline_sweep;
pub mod postgres_calls;
pub mod postgres_jobs;
mod postgres_meetings;
pub mod postgres_store;
pub mod reminder_port;
mod route_groups;
mod routes;
pub mod serve;
mod shutdown;
pub mod store_port;
pub mod worker;
