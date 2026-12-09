//! `lifefs drive upload <file> [--folder a/b]` and `lifefs drive download <id> <dest>`: one file
//! to or from the archive's Drive, under `drive.root_folder`. Each transfer is checked against
//! the size and SHA-256 Drive reports. Sign-in is a server setting, so there is no
//! `drive sign-in`.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use lifefs_core::DriveFileId;

use crate::drive_grant::{DriveGrants, DrivePurpose};
use crate::registry::{Context, RunCommand};

#[derive(clap::Args)]
pub(crate) struct DriveUpload {
    /// The file to upload.
    file: PathBuf,
    /// Folders under the archive's root folder, separated by `/`. Missing folders are created.
    #[arg(long, default_value = "")]
    folder: String,
}

impl RunCommand for DriveUpload {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let folder_names = folder_names(&self.folder)?;
        let drive = DriveGrants::connect(&context.config, DrivePurpose::NewUpload)?
            .drive()
            .await?;
        let uploaded = drive.upload_file(&self.file, &folder_names).await?;
        writeln!(
            std::io::stdout().lock(),
            "{}  uploaded  {} bytes  sha256 {}  {}",
            uploaded.id,
            uploaded.bytes,
            uploaded.sha256.as_str(),
            uploaded.web_view_link,
        )?;
        Ok(ExitCode::SUCCESS)
    }
}

#[derive(clap::Args)]
pub(crate) struct DriveDownload {
    /// The Drive file id.
    id: String,
    /// Where to write the file. The command refuses a path that exists.
    dest: PathBuf,
}

impl RunCommand for DriveDownload {
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode> {
        let id = DriveFileId::parse(&self.id)?;
        let drive = DriveGrants::connect(&context.config, DrivePurpose::NewUpload)?
            .drive()
            .await?;
        let downloaded = drive.download_file(&id, &self.dest).await?;
        writeln!(
            std::io::stdout().lock(),
            "{}  downloaded  {} bytes  sha256 {}  {}",
            id,
            downloaded.bytes,
            downloaded.sha256.as_str(),
            self.dest.display(),
        )?;
        Ok(ExitCode::SUCCESS)
    }
}

fn folder_names(folder: &str) -> anyhow::Result<Vec<&str>> {
    if folder.is_empty() {
        return Ok(Vec::new());
    }
    folder
        .split('/')
        .map(|name| if name.is_empty() { None } else { Some(name) })
        .collect::<Option<Vec<_>>>()
        .context("--folder holds an empty name; write it as a/b with no leading or doubled '/'")
}
