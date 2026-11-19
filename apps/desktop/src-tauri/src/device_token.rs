//! The device token, from the Keychain (decision 14). It prints as `<set>`, so no log or debug
//! output can show it.

use std::fmt;

/// The Keychain item: `security add-generic-password -s app.lifefs.desktop -a device-token -w`.
const KEYCHAIN_SERVICE: &str = "app.lifefs.desktop";
const KEYCHAIN_ACCOUNT: &str = "device-token";
/// Debug builds only: a file holding the token, read in place of the Keychain. Each new unsigned
/// build is a new app to the Keychain, which blocks start on an access prompt.
#[cfg(debug_assertions)]
const DEV_TOKEN_FILE_VARIABLE: &str = "LIFEFS_DEV_TOKEN_FILE";

#[derive(Clone)]
pub struct DeviceToken(String);

impl fmt::Debug for DeviceToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<set>")
    }
}

impl DeviceToken {
    /// Reads the token. `None` when the item is missing or the Keychain refuses; the tray then
    /// shows how to add it.
    #[must_use]
    pub fn read() -> Option<Self> {
        #[cfg(debug_assertions)]
        if let Some(file) = std::env::var_os(DEV_TOKEN_FILE_VARIABLE) {
            let token = std::fs::read_to_string(file).ok()?;
            return Some(Self(token.trim().to_owned())).filter(|token| !token.0.is_empty());
        }
        let Ok(entry) = keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT) else {
            crate::log::warn("keychain.open_failed", "could not open the Keychain");
            return None;
        };
        match entry.get_password() {
            Ok(token) if !token.trim().is_empty() => Some(Self(token.trim().to_owned())),
            Ok(_) | Err(keyring::Error::NoEntry) => None,
            Err(_) => {
                crate::log::warn("keychain.read_failed", "could not read the device token");
                None
            }
        }
    }

    /// The token text, for the `Authorization` header and the webview's client only.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}
