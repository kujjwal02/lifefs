//! The secrets key (decision 28): 32 random bytes, base64 in a file of mode 0600 whose path the
//! server config holds. The server loads it once at start and keeps it in `SettingsService`.
//! Unix only: the mode check is the point, and the server runs on macOS and Linux.

use std::fs::{File, Permissions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chacha20poly1305::aead::{Aead as _, Generate as _, Payload};
use chacha20poly1305::{Key, KeyInit as _, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac as _};
use sha2::Sha256;
use zeroize::{Zeroize as _, Zeroizing};

use crate::SettingsError;
use crate::secret::{SealedSecret, SecretSlot, SecretValue};

const REQUIRED_MODE: u32 = 0o600;

// A key file is one base64 line; anything much longer is the wrong file.
const MAX_KEY_FILE_BYTES: u64 = 256;

// HKDF info for the import ledger subkey. A subkey, so a ledger digest never equals anything
// the cipher key produces.
const IMPORT_LEDGER_INFO: &[u8] = b"lifefs import ledger";

/// The loaded secrets key. It has no `Debug`, so it cannot reach a log line.
pub struct SecretKey {
    cipher: XChaCha20Poly1305,
    import_ledger_mac: Hmac<Sha256>,
}

impl SecretKey {
    /// Writes a new random key to `path`, created with mode 0600. Refuses to replace a file:
    /// a new key would make every sealed secret unreadable. The key goes to a temp file in the
    /// same folder first, so a failed write leaves no partial key file at `path`.
    ///
    /// # Errors
    ///
    /// `SettingsError::KeyFile` naming the path, when it exists or cannot be written.
    pub fn create_file(path: &Path) -> Result<(), SettingsError> {
        let mut key = Key::try_generate().map_err(|error| key_file_error(path, &error))?;
        let mut line = Zeroizing::new(BASE64.encode(key));
        line.push('\n');
        key.as_mut_slice().zeroize();
        let folder = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            Some(_) | None => Path::new("."),
        };
        let mut staged = tempfile::Builder::new()
            .prefix(".lifefs-key-")
            .permissions(Permissions::from_mode(REQUIRED_MODE))
            .tempfile_in(folder)
            .map_err(|error| key_file_error(path, &error))?;
        staged
            .write_all(line.as_bytes())
            .and_then(|()| staged.as_file().sync_all())
            .map_err(|error| key_file_error(path, &error))?;
        // A link, not a plain rename, so an existing file is refused rather than replaced. On
        // failure the temp file is removed when `persist_noclobber` hands it back and it drops.
        staged
            .persist_noclobber(path)
            .map(drop)
            .map_err(|error| key_file_error(path, &error.error))
    }

    /// Reads the key at `path`. Refuses a file whose mode is not exactly 0600.
    ///
    /// # Errors
    ///
    /// `SettingsError::KeyFileMode` for a wrong mode, `SettingsError::KeyFile` for a missing,
    /// unreadable or malformed file.
    pub fn load(path: &Path) -> Result<Self, SettingsError> {
        let file = File::open(path).map_err(|error| key_file_error(path, &error))?;
        let metadata = file
            .metadata()
            .map_err(|error| key_file_error(path, &error))?;
        if !metadata.is_file() || metadata.len() > MAX_KEY_FILE_BYTES {
            return Err(key_file_error(path, &"not a key file"));
        }
        check_mode(path, &metadata)?;
        // The text, the decoded bytes and the derived subkey are wiped when they drop, on the
        // error paths too, so no copy of the key outlives this call outside the cipher and MAC.
        let mut text = Zeroizing::new(String::new());
        file.take(MAX_KEY_FILE_BYTES)
            .read_to_string(&mut text)
            .map_err(|error| key_file_error(path, &error))?;
        let bytes = Zeroizing::new(
            BASE64
                .decode(text.trim())
                .map_err(|_| key_file_error(path, &"not base64"))?,
        );
        let mut key = Key::try_from(bytes.as_slice())
            .map_err(|_| key_file_error(path, &"the key is not 32 bytes"))?;
        let cipher = XChaCha20Poly1305::new(&key);
        key.as_mut_slice().zeroize();
        let mut ledger_key = Zeroizing::new([0_u8; 32]);
        Hkdf::<Sha256>::new(None, &bytes)
            .expand(IMPORT_LEDGER_INFO, ledger_key.as_mut_slice())
            .map_err(|_| key_file_error(path, &"could not derive the import ledger key"))?;
        let import_ledger_mac = Hmac::<Sha256>::new_from_slice(ledger_key.as_slice())
            .map_err(|_| key_file_error(path, &"could not derive the import ledger key"))?;
        Ok(Self {
            cipher,
            import_ledger_mac,
        })
    }

    /// The import ledger's digest of a secret: HMAC-SHA256 of kind, subject and value under a
    /// subkey of this key. Equal input gives an equal digest, so a re-import is a no-op, and
    /// without the key file no guess at the value can be checked against the ledger.
    #[must_use]
    pub fn import_ledger_digest(&self, slot: &SecretSlot, value: &SecretValue) -> [u8; 32] {
        let mut mac = self.import_ledger_mac.clone();
        // Kind and subject hold no NUL, so only the last part can, and the split is unambiguous.
        mac.update(slot.kind().as_str().as_bytes());
        mac.update(b"\0");
        mac.update(slot.subject().as_bytes());
        mac.update(b"\0");
        mac.update(value.expose().as_bytes());
        mac.finalize().into_bytes().into()
    }

    /// Seals `value` for `slot` under a new random nonce. The slot is bound in as associated
    /// data, so a sealed value copied to another row does not open.
    pub(crate) fn seal(
        &self,
        slot: &SecretSlot,
        value: &SecretValue,
    ) -> Result<SealedSecret, SettingsError> {
        let nonce = XNonce::try_generate().map_err(|error| SettingsError::Seal {
            kind: slot.kind(),
            reason: error.to_string(),
        })?;
        let aad = associated_data(slot);
        let ciphertext = self
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: value.expose().as_bytes(),
                    aad: &aad,
                },
            )
            .map_err(|_| SettingsError::Seal {
                kind: slot.kind(),
                reason: "the cipher refused the value".to_owned(),
            })?;
        Ok(SealedSecret {
            nonce: nonce.to_vec(),
            ciphertext,
        })
    }

    pub(crate) fn open(
        &self,
        slot: &SecretSlot,
        sealed: &SealedSecret,
    ) -> Result<SecretValue, SettingsError> {
        let unopened = || SettingsError::Open { kind: slot.kind() };
        let nonce = XNonce::try_from(sealed.nonce.as_slice()).map_err(|_| unopened())?;
        let aad = associated_data(slot);
        let clear = self
            .cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: &sealed.ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| unopened())?;
        String::from_utf8(clear)
            .map(SecretValue::new)
            .map_err(|_| unopened())
    }
}

fn associated_data(slot: &SecretSlot) -> Vec<u8> {
    format!("lifefs secret v1\0{}\0{}", slot.kind(), slot.subject()).into_bytes()
}

fn key_file_error(path: &Path, reason: &dyn std::fmt::Display) -> SettingsError {
    SettingsError::KeyFile {
        path: PathBuf::from(path),
        reason: reason.to_string(),
    }
}

fn check_mode(path: &Path, metadata: &std::fs::Metadata) -> Result<(), SettingsError> {
    let mode = metadata.permissions().mode() & 0o777;
    if mode == REQUIRED_MODE {
        Ok(())
    } else {
        Err(SettingsError::KeyFileMode {
            path: PathBuf::from(path),
            mode,
        })
    }
}
