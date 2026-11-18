//! The lifefs API server: bearer tokens with scopes, the observation upload, search, `/health`,
//! the `OpenAPI` document, the job worker with the meeting steps, and the pipeline sweep. Storage is behind [`store_port::ServerStore`].

pub mod access;
pub mod api_error;
pub mod app;
pub mod bearer;
pub mod config;
pub mod guard;
pub mod lease_sweeper;
pub mod meeting_steps;
pub mod pipeline_sweep;
pub mod postgres_store;
mod routes;
pub mod serve;
pub mod store_port;
pub mod worker;
