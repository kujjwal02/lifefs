//! `lifefs ingest <file> --kind meet|slack-huddle [--session <id>]`: uploads a saved call log to
//! the server as observations, one per line, as the extension or the huddle reader would have.
//! The server opens or moves the call and queues its pipeline, so no step runs here. The file
//! holds one JSON body per line. An upload sent again is a no-op, because each line keeps the
//! id `<session>:<line number>`.
//!
//! Every line is read with its source's own parser before the first upload, so a bad file
//! uploads nothing.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use jiff::Timestamp;
use lifefs_core::SourceKind;
use reqwest::{Method, StatusCode};

use crate::registry::{Context, RunCommand};
use crate::server_client::{ServerClient, refusal_text};

const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// The call sources a saved log can come from.
#[derive(Clone, Copy, clap::ValueEnum)]
enum IngestKind {
    /// Meet lines from the Chrome extension: captions, chat, roster, call start and end.
    Meet,
    /// Slack huddle lines from the huddle reader.
    SlackHuddle,
}

impl IngestKind {
    const fn source(self) -> SourceKind {
        match self {
            Self::Meet => SourceKind::Meet,
            Self::SlackHuddle => SourceKind::SlackHuddle,
        }
    }

    /// When the line was observed, or the parser's refusal.
    fn observed_at(self, body: &str) -> anyhow::Result<Timestamp> {
        match self {
            Self::Meet => {
                let lines = lifefs_source_meet::read_lines(&[body])?;
                let line = lines.first().context("the line holds no Meet event")?;
                Ok(line.received_at)
            }
            Self::SlackHuddle => {
                let lines = lifefs_source_slack_huddle::read_lines(&[body])?;
                let line = lines.first().context("the line holds no huddle event")?;
                Ok(line.seen_at())
            }
        }
    }
}

#[derive(clap::Args)]
pub(crate) struct Ingest {
    /// A saved log: one JSON body per line.
    input_file: PathBuf,
    #[arg(long, value_enum)]
    kind: IngestKind,
    /// The call's stream key. Defaults to the file name without its extension. Two files with
    /// the same session id and line numbers name the same observations.
    #[arg(long)]
    session: Option<String>,
}

/// One validated line, ready to send.
struct ParsedLine {
    external_id: String,
    observed_at: Timestamp,
    body: String,
}

#[derive(Default)]
struct UploadCounts {
    inserted: usize,
    unchanged: usize,
    conflicts: usize,
}

impl RunCommand for Ingest {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let session = match self.session {
            Some(session) => session,
            None => self
                .input_file
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_owned)
                .context("the file name is not UTF-8; pass --session")?,
        };
        let text = std::fs::read_to_string(&self.input_file)
            .with_context(|| format!("could not read {}", self.input_file.display()))?;
        let lines = parse_lines(&text, self.kind, &session)?;
        if lines.is_empty() {
            anyhow::bail!("{} holds no line", self.input_file.display());
        }
        let client = ServerClient::connect(&context.config, UPLOAD_TIMEOUT)?;
        let mut counts = UploadCounts::default();
        for line in &lines {
            upload(&client, self.kind.source(), &session, line, &mut counts).await?;
        }
        writeln!(
            std::io::stdout().lock(),
            "session {session}: {} lines, {} stored, {} unchanged, {} conflicts",
            lines.len(),
            counts.inserted,
            counts.unchanged,
            counts.conflicts,
        )?;
        Ok(if counts.conflicts == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }
}

fn parse_lines(text: &str, kind: IngestKind, session: &str) -> anyhow::Result<Vec<ParsedLine>> {
    let mut parsed = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let body = raw.trim();
        if body.is_empty() {
            continue;
        }
        let line_number = index + 1;
        let observed_at = kind
            .observed_at(body)
            .with_context(|| format!("line {line_number} is not a {} line", kind.source()))?;
        parsed.push(ParsedLine {
            external_id: format!("{session}:{line_number}"),
            observed_at,
            body: body.to_owned(),
        });
    }
    Ok(parsed)
}

async fn upload(
    client: &ServerClient,
    source: SourceKind,
    session: &str,
    line: &ParsedLine,
    counts: &mut UploadCounts,
) -> anyhow::Result<()> {
    // The payload goes in as the file's own bytes: the server hashes them, and a re-sent upload
    // must carry the same bytes to count as unchanged.
    let request_body = format!(
        r#"{{"stream_key":{},"observed_at":{},"payload":{}}}"#,
        serde_json::to_string(session)?,
        serde_json::to_string(&line.observed_at)?,
        line.body,
    );
    let source_name: &'static str = source.into();
    let response = client
        .request(
            Method::PUT,
            &["observations", source_name, line.external_id.as_str()],
        )?
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(request_body)
        .send()
        .await
        .context("lifefs-server cannot be reached; check LIFEFS_SERVER_URL")?;
    match response.status() {
        StatusCode::CREATED => counts.inserted += 1,
        StatusCode::OK => counts.unchanged += 1,
        StatusCode::CONFLICT => counts.conflicts += 1,
        _ => anyhow::bail!("{} for {}", refusal_text(response).await, line.external_id),
    }
    Ok(())
}
