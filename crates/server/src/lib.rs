//! The lifefs API server: bearer tokens with scopes, the observation upload, search, `/health`,
//! the `OpenAPI` document, and the job worker. Storage is behind [`store_port::ServerStore`].

pub mod access;
pub mod api_error;
pub mod app;
pub mod bearer;
pub mod config;
pub mod guard;
pub mod job_port;
pub mod lease_sweeper;
pub mod postgres_jobs;
pub mod postgres_store;
mod routes;
pub mod serve;
pub mod store_port;
pub mod worker;
