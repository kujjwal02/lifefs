//! Reads a server reply body into its generated type. A value outside a closed set fails the
//! read with the field's path, such as `failed_jobs[0].failure_cause`, and serde's list of the
//! valid names, so the log says which field the server and the desktop disagree on.

use serde::de::DeserializeOwned;

use super::{ServerClient, ServerError};

/// Why a reply body did not become its type.
#[derive(Debug, thiserror::Error)]
pub enum ReplyFailure {
    #[error("the body did not arrive: {0}")]
    Body(#[source] reqwest::Error),
    #[error("{0}")]
    Shape(#[source] serde_path_to_error::Error<serde_json::Error>),
    #[error("the body has text after its JSON value: {0}")]
    TrailingText(#[source] serde_json::Error),
}

impl ServerClient {
    /// The body of a successful answer as `T`.
    ///
    /// # Errors
    ///
    /// `ServerError::Reply` when the body does not arrive or is not a `T`.
    pub(crate) async fn read_reply<T: DeserializeOwned>(
        response: reqwest::Response,
    ) -> Result<T, ServerError> {
        Self::parse_reply(&Self::read_body(response).await?)
    }

    /// The body of a successful answer, unparsed, for a reply read in more than one step.
    ///
    /// # Errors
    ///
    /// `ServerError::Reply` when the body does not arrive.
    pub(crate) async fn read_body(response: reqwest::Response) -> Result<Vec<u8>, ServerError> {
        response
            .bytes()
            .await
            .map(|body| body.to_vec())
            .map_err(|error| ServerError::Reply(ReplyFailure::Body(error)))
    }

    /// `body` as `T`.
    ///
    /// # Errors
    ///
    /// `ServerError::Reply` when `body` is not a `T`.
    pub(crate) fn parse_reply<T: DeserializeOwned>(body: &[u8]) -> Result<T, ServerError> {
        let mut json = serde_json::Deserializer::from_slice(body);
        let reply = serde_path_to_error::deserialize(&mut json)
            .map_err(|error| ServerError::Reply(ReplyFailure::Shape(error)))?;
        json.end()
            .map_err(|error| ServerError::Reply(ReplyFailure::TrailingText(error)))?;
        Ok(reply)
    }
}
