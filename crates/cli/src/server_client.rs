//! One authenticated HTTP client for the commands that call lifefs-server. The token comes
//! from the file `LIFEFS_TOKEN_FILE` names and goes only into the `Authorization` header. Token
//! bytes in the environment or on argv are refused: every child process would inherit them.

use std::fs::File;
use std::io::Read as _;
use std::time::Duration;

use anyhow::Context as _;
use reqwest::header::{AUTHORIZATION, HeaderValue};
use url::Url;

use crate::config::{CliConfig, TOKEN_FILE_VARIABLE};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The server's base URL, an HTTP client, and the bearer value for its requests.
pub(crate) struct ServerClient {
    http: reqwest::Client,
    base: Url,
    authorization: HeaderValue,
}

impl ServerClient {
    /// `request_timeout` bounds one request, so a stalled server cannot hold the command.
    ///
    /// # Errors
    /// The config error naming the missing or invalid variable, or a token file problem.
    pub(crate) fn connect(config: &CliConfig, request_timeout: Duration) -> anyhow::Result<Self> {
        let target = config.require_server()?;
        let authorization = authorization(&target.token_file)?;
        let http = reqwest::Client::builder()
            // A redirect would carry the token to another host.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(request_timeout)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .context("could not build the HTTP client")?;
        Ok(Self {
            http,
            base: target.base,
            authorization,
        })
    }

    /// A request to the path of `segments` under the base URL, with the bearer set. Each
    /// segment is percent-encoded, so an id with a `/` or `:` stays one segment.
    ///
    /// # Errors
    /// When the base URL cannot take path segments.
    pub(crate) fn request(
        &self,
        method: reqwest::Method,
        segments: &[&str],
    ) -> anyhow::Result<reqwest::RequestBuilder> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|()| anyhow::anyhow!("the server URL cannot hold a path"))?
            .pop_if_empty()
            .extend(segments);
        Ok(self
            .http
            .request(method, url)
            .header(AUTHORIZATION, self.authorization.clone()))
    }
}

/// The server's `ApiError` message, which holds no secret, or the status alone.
pub(crate) async fn refusal_text(response: reqwest::Response) -> String {
    let status = response.status().as_u16();
    let message = response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|body| {
            body.get("message")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
    match message {
        Some(message) => format!("lifefs-server answered HTTP {status}: {message}"),
        None => format!("lifefs-server answered HTTP {status}"),
    }
}

/// The `Authorization` header value, marked sensitive so no debug output prints it. The file
/// is opened once and checked on the open handle, so a file swapped in after the check is never
/// read. The errors name the variable and never the token.
pub(crate) fn authorization(token_path: &std::path::Path) -> anyhow::Result<HeaderValue> {
    let unreadable = || anyhow::anyhow!("the file in {TOKEN_FILE_VARIABLE} cannot be read");
    let mut file = File::open(token_path).map_err(|_unreadable| unreadable())?;
    let metadata = file.metadata().map_err(|_unreadable| unreadable())?;
    if is_exposed(&metadata) {
        anyhow::bail!(
            "the file in {TOKEN_FILE_VARIABLE} is open to group or others, or another user owns it; \
             run `chmod 600` on it as its owner"
        );
    }
    let mut token = String::new();
    file.read_to_string(&mut token)
        .map_err(|_unreadable| unreadable())?;
    let mut value =
        HeaderValue::from_str(&format!("Bearer {}", token.trim())).map_err(|_invalid| {
            anyhow::anyhow!("the file in {TOKEN_FILE_VARIABLE} holds a character a header cannot")
        })?;
    value.set_sensitive(true);
    Ok(value)
}

/// Whether another local user can read or replace the token file, as ssh checks a private key.
#[cfg(unix)]
fn is_exposed(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    const GROUP_OR_OTHERS: u32 = 0o077;
    metadata.mode() & GROUP_OR_OTHERS != 0 || metadata.uid() != rustix::process::geteuid().as_raw()
}

#[cfg(not(unix))]
fn is_exposed(_metadata: &std::fs::Metadata) -> bool {
    false
}
