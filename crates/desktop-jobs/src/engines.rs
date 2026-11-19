//! The two speech engines a job uses, built once per host process.

use std::path::Path;

use lifefs_stt::DeepgramProxy;
use lifefs_stt_local::Parakeet;

use crate::error::DesktopJobError;

/// Parakeet on this machine, and Deepgram behind the server's proxy route.
pub struct SpeechEngines {
    pub(crate) parakeet: Parakeet,
    pub(crate) deepgram: DeepgramProxy,
}

impl SpeechEngines {
    /// Loads Parakeet from `models` and points the proxy client at `server` with the token in
    /// `device_token_file`.
    ///
    /// # Errors
    ///
    /// Returns `LoadModel` when the model is not installed or does not load, `ServerUrl`,
    /// `ReadFile` for the token file, or `Speech` when the HTTP client cannot be built.
    pub fn load(
        models: &Path,
        server: &str,
        device_token_file: &Path,
    ) -> Result<Self, DesktopJobError> {
        let server_url = url::Url::parse(server).map_err(|source| DesktopJobError::ServerUrl {
            raw: server.to_owned(),
            source,
        })?;
        let device_token = std::fs::read_to_string(device_token_file)
            .map_err(|source| DesktopJobError::ReadFile {
                path: device_token_file.to_path_buf(),
                source,
            })?
            .trim()
            .to_owned();
        Ok(Self {
            parakeet: load_parakeet(models)?,
            deepgram: DeepgramProxy::new(server_url, device_token)?,
        })
    }
}

fn load_parakeet(models: &Path) -> Result<Parakeet, DesktopJobError> {
    Parakeet::load(models).map_err(|error| DesktopJobError::LoadModel {
        detail: error.to_string(),
    })
}
