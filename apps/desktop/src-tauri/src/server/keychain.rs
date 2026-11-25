//! The two tokens of a remote server the user chose in Settings, kept in the macOS Keychain as
//! generic passwords. The app writes and reads them; no file, log line or argument holds them.
//! The job host gets the device token on its stdin.

use lifefs_device_token::{DeviceToken, DeviceTokenProblem};

use super::TokenFile;

/// One Keychain service per build, so a dev build never reads the installed app's tokens.
fn service() -> String {
    format!("{}.server", crate::app_dirs::IDENTIFIER)
}

const fn account(file: TokenFile) -> &'static str {
    match file {
        TokenFile::Device => "device",
        TokenFile::MainWindow => "main-window",
    }
}

/// Where the token is, for a message to the user.
pub(super) fn shown_place(file: TokenFile) -> String {
    format!("the Keychain item {} ({})", service(), account(file))
}

#[derive(Debug, thiserror::Error)]
pub enum KeychainError {
    #[error("the Keychain refused the {account} token ({code})")]
    Refused { account: &'static str, code: i32 },
    #[cfg(not(target_os = "macos"))]
    #[error("the Keychain exists on macOS only")]
    Unsupported,
}

#[cfg(target_os = "macos")]
mod mac {
    use security_framework::passwords;

    use super::{KeychainError, TokenFile, account, service};
    use lifefs_device_token::{DeviceToken, DeviceTokenProblem};

    /// `errSecItemNotFound`.
    const ITEM_NOT_FOUND: i32 = -25300;

    pub(super) fn read(file: TokenFile) -> Result<DeviceToken, DeviceTokenProblem> {
        match passwords::get_generic_password(&service(), account(file)) {
            Ok(bytes) => String::from_utf8(bytes)
                .map_err(|_| DeviceTokenProblem::Malformed)
                .and_then(|text| DeviceToken::parse(&text)),
            Err(error) if error.code() == ITEM_NOT_FOUND => Err(DeviceTokenProblem::Missing),
            Err(error) => {
                crate::log::warn(
                    "keychain.read_failed",
                    &format!(
                        "the Keychain did not give a server token (status {})",
                        error.code()
                    ),
                );
                Err(DeviceTokenProblem::Unreadable)
            }
        }
    }

    pub(super) fn write(file: TokenFile, token: &DeviceToken) -> Result<(), KeychainError> {
        passwords::set_generic_password(&service(), account(file), token.reveal().as_bytes())
            .map_err(|error| KeychainError::Refused {
                account: account(file),
                code: error.code(),
            })
    }

    pub(super) fn remove(file: TokenFile) -> Result<(), KeychainError> {
        match passwords::delete_generic_password(&service(), account(file)) {
            Err(error) if error.code() != ITEM_NOT_FOUND => Err(KeychainError::Refused {
                account: account(file),
                code: error.code(),
            }),
            Ok(()) | Err(_) => Ok(()),
        }
    }
}

#[cfg(target_os = "macos")]
use mac::{read as read_item, remove as remove_item, write as write_item};

#[cfg(not(target_os = "macos"))]
fn read_item(_file: TokenFile) -> Result<DeviceToken, DeviceTokenProblem> {
    Err(DeviceTokenProblem::Missing)
}

#[cfg(not(target_os = "macos"))]
fn write_item(_file: TokenFile, _token: &DeviceToken) -> Result<(), KeychainError> {
    Err(KeychainError::Unsupported)
}

#[cfg(not(target_os = "macos"))]
fn remove_item(_file: TokenFile) -> Result<(), KeychainError> {
    Ok(())
}

pub(super) fn read(file: TokenFile) -> Result<DeviceToken, DeviceTokenProblem> {
    read_item(file)
}

/// Stores both tokens, replacing any stored before.
///
/// # Errors
///
/// The `KeychainError` of the first write that failed.
pub fn store(device: &DeviceToken, main_window: &DeviceToken) -> Result<(), KeychainError> {
    write_item(TokenFile::Device, device)?;
    write_item(TokenFile::MainWindow, main_window)
}

/// Removes both tokens. A token that is not there counts as removed.
///
/// # Errors
///
/// The `KeychainError` of the first removal that failed.
pub fn forget() -> Result<(), KeychainError> {
    remove_item(TokenFile::Device)?;
    remove_item(TokenFile::MainWindow)
}

/// Whether both tokens are in the Keychain and usable.
#[must_use]
pub fn holds_both() -> bool {
    read(TokenFile::Device).is_ok() && read(TokenFile::MainWindow).is_ok()
}
