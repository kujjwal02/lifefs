//! The Advanced pane's server choice: the app's own server, or a remote one with its two tokens.
//! The choice lives in the per-Mac settings file and the tokens in two owner-only files. The app reads
//! both at launch only: the server keeper, the job host, the webviews' HTTP grant and the
//! drainer all start from the launch's server, so a change asks for a restart.
//! `LIFEFS_SERVER_URL` wins over the choice at every launch from a shell that sets it.

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri hands commands their `State` by value"
)]

use std::fmt;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use lifefs_device_token::{DeviceToken, DeviceTokenProblem};
use lifefs_settings::{RemoteServerUrl, ServerChoice};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::app_dirs::AppDirs;
use crate::commands::CommandError;
use crate::server::TokenStore;
use crate::server::{forget_remote_tokens, holds_both_remote_tokens, store_remote_tokens};
use crate::server_source::{ServerInUse, ServerMachine, ServerSource};
use crate::state::DesktopState;

/// Whether the stored token files of a remote choice are there and usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TokenFiles {
    Stored,
    Missing,
}

/// The stored choice. The tokens never leave the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChosenServer {
    Local,
    Remote { url: String, tokens: TokenFiles },
}

/// When the stored choice takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceTakesEffect {
    /// This launch uses it.
    InEffect,
    /// Saved since launch. The server keeper, the job host and the webviews' HTTP grant start
    /// once per launch, so the app uses it after Quit and a new start.
    RestartNeeded,
    /// `LIFEFS_SERVER_URL` is set, so launches from that shell keep using it.
    EnvironmentOverrides,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ServerChoiceView {
    pub choice: ChosenServer,
    pub in_use: ServerInUse,
    pub takes_effect: ChoiceTakesEffect,
}

/// A token the user pasted. `Debug` prints `<set>`.
#[derive(Deserialize, specta::Type)]
#[serde(transparent)]
pub struct PastedToken(#[specta(type = String)] String);

impl fmt::Debug for PastedToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<set>")
    }
}

/// What the user saves. A remote server takes both of the app's tokens: the device token opens
/// the menu, Settings and background routes, the main window token the main window's.
#[derive(Debug, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServerChoiceInput {
    Local,
    Remote {
        url: String,
        device_token: PastedToken,
        main_window_token: PastedToken,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SinceLaunch {
    Unchanged,
    Saved,
}

/// The server this launch chose, and whether the user saved a choice since.
pub struct LaunchedServer {
    in_use: ServerInUse,
    machine: ServerMachine,
    /// The token folder this launch reads. A save keeps it, so a reconnect finds its tokens.
    launch_token_folder: Option<PathBuf>,
    since_launch: Mutex<SinceLaunch>,
}

impl LaunchedServer {
    #[must_use]
    pub fn of(source: &ServerSource) -> Self {
        let in_use = source.in_use();
        let launch_token_folder = match &source.address().tokens {
            TokenStore::Folder(folder) => folder.clone(),
        };
        Self {
            in_use,
            machine: source.machine(),
            launch_token_folder,
            since_launch: Mutex::new(SinceLaunch::Unchanged),
        }
    }

    /// The machine this launch's server runs on.
    #[must_use]
    pub const fn machine(&self) -> ServerMachine {
        self.machine
    }

    fn view(&self, choice: &ServerChoice, dirs: &AppDirs) -> ServerChoiceView {
        let since_launch = *self
            .since_launch
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let takes_effect = match (&self.in_use, since_launch) {
            (ServerInUse::Environment { .. }, _) => ChoiceTakesEffect::EnvironmentOverrides,
            (ServerInUse::Own { .. } | ServerInUse::Remote { .. }, SinceLaunch::Saved) => {
                ChoiceTakesEffect::RestartNeeded
            }
            (ServerInUse::Own { .. } | ServerInUse::Remote { .. }, SinceLaunch::Unchanged) => {
                ChoiceTakesEffect::InEffect
            }
        };
        let choice = match choice {
            ServerChoice::Local => ChosenServer::Local,
            ServerChoice::Remote { url } => ChosenServer::Remote {
                url: url.as_url().as_str().to_owned(),
                tokens: if holds_both_remote_tokens(&dirs.remote_server(url)) {
                    TokenFiles::Stored
                } else {
                    TokenFiles::Missing
                },
            },
        };
        ServerChoiceView {
            choice,
            in_use: self.in_use.clone(),
            takes_effect,
        }
    }
}

/// The stored server choice, the server this launch uses, and when the choice takes effect.
/// Never returns a token.
#[tauri::command]
#[specta::specta]
pub fn server_choice(
    state: State<'_, DesktopState>,
    launched: State<'_, LaunchedServer>,
) -> ServerChoiceView {
    launched.view(&state.settings().server, state.dirs())
}

fn pasted(field: &str, token: &PastedToken) -> Result<DeviceToken, CommandError> {
    DeviceToken::parse(&token.0).map_err(|problem| {
        CommandError::new(match problem {
            DeviceTokenProblem::Missing => format!("{field} is empty."),
            DeviceTokenProblem::Malformed
            | DeviceTokenProblem::Exposed
            | DeviceTokenProblem::Unreadable => {
                format!("{field} holds characters a server token cannot have.")
            }
        })
    })
}

fn token_files_not_written(error: &std::io::Error) -> CommandError {
    crate::log::warn(
        "remote_tokens.write_failed",
        &format!("the server token files were not written: {error}"),
    );
    CommandError::new(format!("The app could not save the tokens: {error}."))
}

/// Saves the server choice. A remote server's tokens go to files before the choice is
/// saved; choosing the app's own server removes them. The app uses the choice from its next
/// launch: the reply says `restart_needed`, or `environment_overrides` while
/// `LIFEFS_SERVER_URL` is set.
///
/// # Errors
///
/// A `CommandError` naming the field for a URL that is not https (or http to this Mac) or an
/// empty or malformed token, and one for a token folder or settings file that refused the write.
#[tauri::command]
#[specta::specta]
pub fn set_server_choice(
    state: State<'_, DesktopState>,
    launched: State<'_, LaunchedServer>,
    choice: ServerChoiceInput,
) -> Result<ServerChoiceView, CommandError> {
    let stored = match &choice {
        ServerChoiceInput::Local => ServerChoice::Local,
        ServerChoiceInput::Remote {
            url,
            device_token,
            main_window_token,
        } => {
            let url = RemoteServerUrl::parse(url)
                .map_err(|problem| CommandError::new(format!("url {problem}.")))?;
            let device = pasted("device_token", device_token)?;
            let main_window = pasted("main_window_token", main_window_token)?;
            let dirs = state.dirs();
            store_remote_tokens(
                &dirs.remote_servers(),
                &dirs.remote_server(&url),
                launched.launch_token_folder.as_deref(),
                &device,
                &main_window,
            )
            .map_err(|error| token_files_not_written(&error))?;
            ServerChoice::Remote { url }
        }
    };
    let settings = state
        .change_settings(|settings| settings.server = stored.clone())
        .map_err(|error| CommandError::new(error.to_string()))?;
    if stored == ServerChoice::Local
        && let Err(error) = forget_remote_tokens(
            &state.dirs().remote_servers(),
            launched.launch_token_folder.as_deref(),
        )
    {
        crate::log::warn(
            "remote_tokens.remove_failed",
            &format!("some old server token files stay: {error}"),
        );
    }
    // Going back to the app's own server from a launch that runs it changes nothing.
    let is_launch_choice = matches!(
        (&stored, &launched.in_use),
        (ServerChoice::Local, ServerInUse::Own { .. })
    );
    *launched
        .since_launch
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = if is_launch_choice {
        SinceLaunch::Unchanged
    } else {
        SinceLaunch::Saved
    };
    tracing::info!("the server choice was saved");
    Ok(launched.view(&settings.server, state.dirs()))
}
