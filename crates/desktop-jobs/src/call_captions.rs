//! Asks the lifefs server whether the call that owns a capture has captions
//! (`GET /calls/captions`, decision 151), and which provider hears a call without them. The reply
//! carries a state and a provider name, no content. A server older than this build answers 404,
//! which fails the run as `CallCaptions`: update the server before the app. Nothing here logs; a
//! failed request is a `ServerFailure`.

use std::time::Duration;

use jiff::Timestamp;
use lifefs_core::CallKey;
use lifefs_device_token::DeviceTokenFile;
use lifefs_settings::TranscriptionProvider;
use serde::Deserialize;

use crate::error::DesktopJobError;
use crate::server_failure::ServerFailure;

const CAPTIONS_ROUTE: &str = "calls/captions";

/// The server reads the call's lines from its own database.
const CAPTIONS_TIMEOUT: Duration = Duration::from_secs(30);

/// The server's reply to `GET /calls/captions`: its part of the caption decision, and the
/// `transcription.provider` in effect now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub(crate) struct CaptionsAnswer {
    pub captions: ServerCaptions,
    pub provider: TranscriptionProvider,
}

/// Whether the call that owns the capture has caption lines, as the server sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ServerCaptions {
    /// The call holds at least one caption line.
    Captioned,
    /// The call ended for good with no caption line.
    Uncaptioned,
    /// No caption line yet, and the call may still get one.
    Unsettled,
}

/// Where the transcribe step asks about a call's captions.
#[derive(Debug, Clone)]
pub(crate) struct CallCaptionsClient {
    captions_url: url::Url,
    device_token: DeviceTokenFile,
}

impl CallCaptionsClient {
    /// `server` is the lifefs server's base URL. No request is sent here.
    ///
    /// # Errors
    ///
    /// Returns `ServerUrl` when `server` is not a URL.
    pub(crate) fn new(
        server: &str,
        device_token: DeviceTokenFile,
    ) -> Result<Self, DesktopJobError> {
        let invalid = |source| DesktopJobError::ServerUrl {
            raw: server.to_owned(),
            source,
        };
        let captions_url = url::Url::parse(server)
            .map_err(invalid)?
            .join(CAPTIONS_ROUTE)
            .map_err(invalid)?;
        Ok(Self {
            captions_url,
            device_token,
        })
    }

    /// One request about the capture of `call_key` whose last sample is at `capture_ended_at`.
    /// The device token file is read each time, so a device paired again while the host runs
    /// sends its new token.
    ///
    /// # Errors
    ///
    /// Returns `DeviceToken` when the token file is not usable, `DeviceTokenRefused` when the
    /// server refuses the token, or `CallCaptions` when the server cannot be reached, answers
    /// with another failure status, or sends a reply this build cannot read.
    pub(crate) fn ask(
        &self,
        call_key: &CallKey,
        capture_ended_at: Timestamp,
    ) -> Result<CaptionsAnswer, DesktopJobError> {
        let device_token = self
            .device_token
            .read()
            .map_err(|problem| DesktopJobError::DeviceToken { problem })?;
        let failed = |error: reqwest::Error| DesktopJobError::CallCaptions {
            failure: ServerFailure::of(&error),
        };
        let http = reqwest::blocking::Client::builder()
            // A redirect would carry the device token to another host.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(CAPTIONS_TIMEOUT)
            .build()
            .map_err(failed)?;
        let mut url = self.captions_url.clone();
        url.query_pairs_mut()
            .append_pair("call_key", call_key.as_str())
            .append_pair("capture_ended_at", &capture_ended_at.to_string());
        let response = http
            .get(url)
            .bearer_auth(device_token.reveal())
            .send()
            .map_err(failed)?;
        let status = response.status();
        if matches!(
            status,
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
        ) {
            return Err(DesktopJobError::DeviceTokenRefused);
        }
        if !status.is_success() {
            return Err(DesktopJobError::CallCaptions {
                failure: ServerFailure::Status(status.as_u16()),
            });
        }
        response.json::<CaptionsAnswer>().map_err(failed)
    }
}
