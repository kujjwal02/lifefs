//! `lifefs restore <call>`: downloads a call folder's archived files from Drive back into it, by
//! the receipt in the folder. A file is written only when it matches the receipt's size and
//! SHA-256, a FLAC stem only when it decodes to the original WAV. A purged call then sends
//! `media_restored` through the server, as the desktop app's restore does, so the server counts
//! the retention again from the restore (decision 95) and the record leaves purged. The record
//! is found before any file is written, so a call the server does not know restores nothing.

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use jiff::Timestamp;
use lifefs_core::{CallAudioLine, CallFolderName, CallKey, SourceKind};
use lifefs_media_archive::{PurgeRecord, restore_call};
use lifefs_store::Store;
use reqwest::{Method, StatusCode};

use crate::call_folder;
use crate::drive_grant::{DriveGrants, DrivePurpose};
use crate::registry::{Context, RunCommand};
use crate::server_client::{ServerClient, refusal_text};

const REPORT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(clap::Args)]
pub(crate) struct Restore {
    /// A call folder name or a meeting id.
    call: String,
}

impl RunCommand for Restore {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let folder = call_folder::resolve(context, &self.call).await?;
        let name = call_folder::name_of(&folder);
        let Some(receipt) = call_folder::receipt(&folder)? else {
            anyhow::bail!("{name} holds no archive receipt, so Drive's files cannot be named");
        };
        // A copy lives in the Drive of the account that uploaded it.
        let purpose = receipt
            .drive_account
            .clone()
            .map_or(DrivePurpose::NewUpload, |account| {
                DrivePurpose::StoredFiles { account }
            });
        let drive = DriveGrants::connect(&context.config, purpose)?
            .drive()
            .await?;
        let restored_line = if let Some(record) = PurgeRecord::read(&folder) {
            let reported_at = first_reported_at(&record, &folder)?;
            Some(restored_line(&context.store().await?, &name, reported_at).await?)
        } else {
            None
        };
        restore_call(&receipt, &folder, &drive).await?;
        let mut out = std::io::stdout().lock();
        writeln!(out, "{name}  restored  {} files", receipt.files.len())?;
        if let Some(line) = restored_line {
            // The purge record stays until the server accepted the line, so a failed report is
            // sent again by the next run.
            report(context, &line).await.with_context(|| {
                format!(
                    "{name}: the files are back, but the server was not told; run restore again"
                )
            })?;
            writeln!(out, "{name}  the server records the media as restored")?;
        }
        PurgeRecord::remove(&folder)?;
        Ok(ExitCode::SUCCESS)
    }
}

/// The `reported_at` of the first run, kept in the purge record before any file is written. A run
/// after a lost reply must send the same line, since `reported_at` is part of its external id.
fn first_reported_at(record: &PurgeRecord, folder: &Path) -> anyhow::Result<Timestamp> {
    if let Some(reported_at) = record.restore_reported_at {
        return Ok(reported_at);
    }
    let reported_at = Timestamp::now();
    PurgeRecord {
        restore_reported_at: Some(reported_at),
        ..record.clone()
    }
    .write(folder)?;
    Ok(reported_at)
}

/// The `media_restored` line of the capture the folder holds, joined to the server's media
/// record by the call key and the capture end.
async fn restored_line(
    store: &Store,
    folder_name: &str,
    reported_at: Timestamp,
) -> anyhow::Result<CallAudioLine> {
    let folder = CallFolderName::parse(folder_name)
        .with_context(|| format!("{folder_name:?} is not a call folder name"))?;
    let meeting = store
        .meeting_of_call_folder(&folder)
        .await?
        .with_context(|| format!("the server holds no call for folder {folder_name}"))?;
    let call = lifefs_store::call_audio::call_of_meeting(store, meeting)
        .await?
        .with_context(|| format!("meeting {meeting} has no call"))?;
    let record = store
        .call_media(call)
        .await?
        .with_context(|| format!("the call of folder {folder_name} has no media record"))?;
    Ok(CallAudioLine::MediaRestored {
        call_key: CallKey::parse(&record.call_key)?,
        at: record.media_at,
        reported_at,
    })
}

/// Stores `line` as a `call-audio` observation, the way the desktop's outbox sends it.
async fn report(context: &Context, line: &CallAudioLine) -> anyhow::Result<()> {
    let client = ServerClient::connect(&context.config, REPORT_TIMEOUT)?;
    let source_name: &'static str = SourceKind::CallAudio.into();
    let external_id = line.external_id();
    let request_body = serde_json::json!({
        "stream_key": line.call_key().as_str(),
        "observed_at": Timestamp::now(),
        "payload": line,
    });
    let response = client
        .request(
            Method::PUT,
            &["observations", source_name, external_id.as_str()],
        )?
        .json(&request_body)
        .send()
        .await
        .context("lifefs-server cannot be reached; check LIFEFS_SERVER_URL")?;
    match response.status() {
        // Sent again after a lost reply, the server finds the same line.
        StatusCode::CREATED | StatusCode::OK => Ok(()),
        _ => anyhow::bail!("{}", refusal_text(response).await),
    }
}
