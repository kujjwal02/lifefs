//! `lifefs restore <call>`: downloads a call folder's archived files from Drive back into it, by
//! the receipt in the folder. A file is written only when it matches the receipt's size and
//! SHA-256, a FLAC stem only when it decodes to the original WAV. The desktop app's restore also
//! tells the server, which counts the retention again from the restore (decision 95); this
//! command does not, so a purged call stays purged in the server's record until the app restores
//! it too.

use std::io::Write as _;
use std::process::ExitCode;

use lifefs_media_archive::{PurgeRecord, restore_call};

use crate::call_folder;
use crate::drive_grant::{DriveGrants, DrivePurpose};
use crate::registry::{Context, RunCommand};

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
        let was_purged = PurgeRecord::read(&folder).is_some();
        restore_call(&receipt, &folder, &drive).await?;
        PurgeRecord::remove(&folder)?;
        let mut out = std::io::stdout().lock();
        writeln!(out, "{name}  restored  {} files", receipt.files.len())?;
        if was_purged {
            writeln!(
                out,
                "{name}  the server still records the media as purged; restore it in the app to tell the server"
            )?;
        }
        Ok(ExitCode::SUCCESS)
    }
}
