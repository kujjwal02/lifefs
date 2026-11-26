//! Stream tickets: the credential a `<video src>` carries, since a media element cannot send a
//! bearer token. A ticket is 32 random bytes in base64url, bound to one meeting file, and lasts
//! 10 minutes from its issue or its last renewal. The table keeps the SHA-256 of each ticket,
//! never the ticket, so a lookup's timing reveals at most a hash prefix.
//!
//! The table lives in server memory: a restart ends every ticket, and the player asks a new one
//! when its stream fails. It holds at most [`TICKET_CAP`] entries. Each write drops the expired
//! ones first, then the one closest to its end when the table is still full. Deleting a meeting
//! ends its tickets ([`StreamTickets::revoke_meeting`]).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use lifefs_core::{DriveFileId, GoogleEmail, MediaPath, MeetingId};
use sha2::{Digest as _, Sha256};

use super::DriveReadScope;

/// How long a ticket opens its file after its issue or its last renewal.
const TICKET_LIFETIME: SignedDuration = SignedDuration::from_mins(10);

/// One owner plays one recording at a time; a few windows and renewals fit far below this.
const TICKET_CAP: usize = 64;

const SECRET_BYTE_COUNT: usize = 32;

/// The ticket text the player puts in the stream URL. No `Debug`: it is a live credential.
pub struct StreamTicket(String);

impl StreamTicket {
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// The meeting file a ticket opens, as the URL names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketBinding {
    pub meeting: MeetingId,
    pub file: MediaPath,
}

/// The Drive file behind a ticket, resolved once at issue, and the account and token scope that
/// read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveSource {
    /// The account whose token read the file at issue.
    pub account: GoogleEmail,
    pub file_id: DriveFileId,
    pub scope: DriveReadScope,
}

struct TicketEntry {
    binding: TicketBinding,
    source: DriveSource,
    expires_at: Timestamp,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct TicketHash([u8; 32]);

impl TicketHash {
    /// `None` for text that is no ticket of this form.
    fn of_text(text: &str) -> Option<Self> {
        let secret = URL_SAFE_NO_PAD
            .decode(text)
            .ok()
            .filter(|bytes| bytes.len() == SECRET_BYTE_COUNT)?;
        Some(Self::of_secret(&secret))
    }

    fn of_secret(secret: &[u8]) -> Self {
        Self(Sha256::digest(secret).into())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("could not read the operating system random source: {0}")]
pub struct TicketMintError(getrandom::Error);

/// The live tickets. Its owner is the server's [`super::DriveStream`].
#[derive(Default)]
pub struct StreamTickets {
    entries: Mutex<HashMap<TicketHash, TicketEntry>>,
}

impl StreamTickets {
    /// A new ticket for `binding`, open until the returned time.
    ///
    /// # Errors
    /// [`TicketMintError`] when the operating system random source fails.
    pub fn issue(
        &self,
        binding: TicketBinding,
        source: DriveSource,
        now: Timestamp,
    ) -> Result<(StreamTicket, Timestamp), TicketMintError> {
        let mut secret = [0_u8; SECRET_BYTE_COUNT];
        getrandom::fill(&mut secret).map_err(TicketMintError)?;
        let expires_at = now.saturating_add(TICKET_LIFETIME).unwrap_or(now);
        let mut entries = self.lock();
        make_room(&mut entries, now);
        entries.insert(
            TicketHash::of_secret(&secret),
            TicketEntry {
                binding,
                source,
                expires_at,
            },
        );
        Ok((StreamTicket(URL_SAFE_NO_PAD.encode(secret)), expires_at))
    }

    /// Moves the end of a live ticket for `binding` to [`TICKET_LIFETIME`] from `now`, so the
    /// stream URL stays the same. `None` when the ticket is unknown, expired, or opens another
    /// file.
    pub fn renew(&self, text: &str, binding: &TicketBinding, now: Timestamp) -> Option<Timestamp> {
        let hash = TicketHash::of_text(text)?;
        let mut entries = self.lock();
        let entry = entries
            .get_mut(&hash)
            .filter(|entry| entry.binding == *binding && entry.expires_at > now)?;
        entry.expires_at = now.saturating_add(TICKET_LIFETIME).unwrap_or(now);
        Some(entry.expires_at)
    }

    /// The Drive file a live ticket for `binding` opens. `None` when the ticket is unknown,
    /// expired, or opens another file.
    pub fn admit(
        &self,
        text: &str,
        binding: &TicketBinding,
        now: Timestamp,
    ) -> Option<DriveSource> {
        let hash = TicketHash::of_text(text)?;
        self.lock()
            .get(&hash)
            .filter(|entry| entry.binding == *binding && entry.expires_at > now)
            .map(|entry| entry.source.clone())
    }

    /// Ends every ticket of `meeting`, so a deleted meeting's stream stops at its next `Range`.
    pub fn revoke_meeting(&self, meeting: MeetingId) {
        self.lock()
            .retain(|_hash, entry| entry.binding.meeting != meeting);
    }

    /// Ends every ticket `account` read, so a removed account or one with Drive playback off
    /// stops streaming at its next `Range`.
    pub fn revoke_account(&self, account: &GoogleEmail) {
        self.lock()
            .retain(|_hash, entry| entry.source.account != *account);
    }

    /// Ends every ticket, as an OAuth client change does.
    pub fn revoke_all(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<TicketHash, TicketEntry>> {
        // Each write leaves the map whole, so a panic elsewhere leaves nothing half-done.
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn make_room(entries: &mut HashMap<TicketHash, TicketEntry>, now: Timestamp) {
    entries.retain(|_hash, entry| entry.expires_at > now);
    if entries.len() < TICKET_CAP {
        return;
    }
    let soonest = entries
        .iter()
        .min_by_key(|(_hash, entry)| entry.expires_at)
        .map(|(hash, _entry)| *hash);
    if let Some(hash) = soonest {
        entries.remove(&hash);
    }
}
