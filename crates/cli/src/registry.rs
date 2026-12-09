//! The command registry. A command is one file under `commands/` with an args type that
//! implements [`RunCommand`], plus one line in a [`command_registry!`] list.

use std::process::ExitCode;

use anyhow::Context as _;
use lifefs_store::Store;

use crate::commands::{
    agents_check, archive, check_quotes, debug_journey, debug_replay, debug_timeline, drive,
    extract, import_mc, ingest, jobs, mcp, media_replay, meetings, note_export, observations_stats,
    reprocess, restore, retry, search, secrets_init_key, secrets_set, sources, sweep, tokens_issue,
    tokens_list, tokens_revoke, transcribe,
};
use crate::config::CliConfig;

/// What every command may use.
pub(crate) struct Context {
    pub config: CliConfig,
}

impl Context {
    /// Connects to the database in `DATABASE_URL`. Only the commands that need it call this.
    pub(crate) async fn store(&self) -> anyhow::Result<Store> {
        let url = self.config.require_database()?;
        Store::connect(url.as_str())
            .await
            .with_context(|| format!("could not connect to DATABASE_URL {url:?}"))
    }
}

pub(crate) trait RunCommand {
    /// Runs the command and prints its output. The exit code reports a failed check.
    async fn run(self, context: &Context) -> anyhow::Result<ExitCode>;
}

/// Declares a clap subcommand enum whose variants each hold one [`RunCommand`], and runs the
/// chosen one.
macro_rules! command_registry {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $( $(#[$variant_meta:meta])* $variant:ident($command:ty), )+
        }
    ) => {
        $(#[$meta])*
        #[derive(clap::Subcommand)]
        $vis enum $name {
            $( $(#[$variant_meta])* $variant($command), )+
        }

        impl $crate::registry::RunCommand for $name {
            async fn run(
                self,
                context: &$crate::registry::Context,
            ) -> anyhow::Result<::std::process::ExitCode> {
                match self {
                    $( Self::$variant(command) => command.run(context).await, )+
                }
            }
        }
    };
}

command_registry! {
    pub(crate) enum Command {
        /// List jobs with their state, tries, last error and times in the server zone.
        Jobs(jobs::Jobs),
        /// Queue failed jobs again.
        Retry(retry::Retry),
        /// List recent calls with their state and note progress, in the server zone.
        Meetings(meetings::Meetings),
        /// Count stored observations.
        #[command(subcommand)]
        Observations(ObservationsCommand),
        /// Export a meeting's note as a markdown file.
        #[command(subcommand)]
        Note(NoteCommand),
        /// Search imported observations and meeting titles.
        Search(search::Search),
        /// Print the verdict on every quote of a meeting's newest extraction.
        CheckQuotes(check_quotes::CheckQuotes),
        /// Run extraction and render again for a meeting; an unchanged note writes 0 bytes.
        Reprocess(reprocess::Reprocess),
        /// Use speech-to-text in every window of one meeting's call.
        Transcribe(transcribe::Transcribe),
        /// Run only the extraction and print the checked notes, or the prompt. Writes nothing.
        Extract(extract::Extract),
        /// Upload a saved Meet or huddle log to the server as observations.
        Ingest(ingest::Ingest),
        /// Run the server's pipeline sweep now.
        Sweep(sweep::Sweep),
        /// Upload a call folder's media to Drive and save its receipt. Deletes nothing.
        Archive(archive::Archive),
        /// Download a call folder's archived media from Drive, checked against its receipt.
        Restore(restore::Restore),
        /// Upload one file to the archive's Drive, or download one.
        #[command(subcommand)]
        Drive(DriveCommand),
        /// Create the key file that seals stored secrets, and store the Google OAuth client.
        #[command(subcommand)]
        Secrets(SecretsCommand),
        /// List sources with their connection state; sign in and pull with its subcommands.
        Sources(sources::Sources),
        /// Issue, list and revoke API tokens.
        #[command(subcommand)]
        Tokens(TokensCommand),
        /// Check the agent runners.
        #[command(subcommand)]
        Agents(AgentsCommand),
        /// Read logs and trace pipeline runs.
        #[command(subcommand)]
        Debug(DebugCommand),
        /// Import history from other tools.
        #[command(subcommand)]
        Import(ImportCommand),
        /// Relay MCP stdio to lifefs-server.
        Mcp(mcp::Mcp),
        /// Back up the database with `pg_dump`, and verify a backup by restoring it.
        #[command(subcommand)]
        Backup(BackupCommand),
        /// Rebuild call media records from the stored media lines.
        #[command(subcommand)]
        Media(MediaCommand),
    }
}

command_registry! {
    pub(crate) enum MediaCommand {
        /// Apply every stored finalize, archive and restore line its record has not taken.
        Replay(media_replay::ReplayMediaLines),
    }
}

command_registry! {
    pub(crate) enum BackupCommand {
        /// Dump the database into a new file and record the run.
        Create(crate::commands::backup::BackupCreate),
        /// Restore a backup into a scratch database, check it, and drop the scratch database.
        Verify(crate::commands::backup::BackupVerify),
    }
}

command_registry! {
    pub(crate) enum DriveCommand {
        /// Upload a file under the archive's root folder and check the copy's size and SHA-256.
        Upload(drive::DriveUpload),
        /// Download a Drive file to a new path and check its size and SHA-256.
        Download(drive::DriveDownload),
    }
}

command_registry! {
    pub(crate) enum NoteCommand {
        /// Write the note's newest revision to the exports folder.
        Export(note_export::NoteExport),
    }
}

command_registry! {
    pub(crate) enum ObservationsCommand {
        /// Count a call source's observations and sum each stream's last seq.
        Stats(observations_stats::ObservationsStats),
    }
}

command_registry! {
    pub(crate) enum ImportCommand {
        /// Load a meeting-capture S0 backup. A second run adds nothing.
        Mc(import_mc::ImportMc),
    }
}

command_registry! {
    pub(crate) enum AgentsCommand {
        /// Run one tiny typed call through the claude-code runner and report ok or the failure.
        Check(agents_check::AgentsCheck),
    }
}

command_registry! {
    pub(crate) enum DebugCommand {
        /// Print log lines of every service on one clock, in the server zone.
        Timeline(debug_timeline::DebugTimeline),
        /// Show a meeting's observations and each job's transitions, in the server zone.
        Journey(debug_journey::DebugJourney),
        /// Run the call detectors over a saved bundle and print each call's problems and failing layer.
        Replay(debug_replay::DebugReplay),
    }
}

command_registry! {
    pub(crate) enum SecretsCommand {
        /// Create a new key file with mode 0600. Never overwrites a file.
        InitKey(secrets_init_key::SecretsInitKey),
        /// Store `google.client_id`, `google.client_secret` or an API key, read from stdin.
        Set(secrets_set::SecretsSet),
    }
}

command_registry! {
    pub(crate) enum TokensCommand {
        /// Issue a token, print it once, and store only its SHA-256.
        Issue(tokens_issue::TokensIssue),
        /// List every token with its scopes, device, creation time and status.
        List(tokens_list::TokensList),
        /// Revoke a token. Its next request gets 401.
        Revoke(tokens_revoke::TokensRevoke),
    }
}
