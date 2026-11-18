//! The Meet code in a Meet link. The shape check comes from mrec `crates/calendar/src/links.rs`
//! (`meet_code`, `validate`): HTTPS only, no userinfo or port, one path part.

use url::Url;

const MEET_HOST: &str = "meet.google.com";
const MAX_LINK_BYTES: usize = 8192;

/// A Meet code such as `abc-defg-hij`: three, four and three lowercase letters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MeetCode(String);

impl MeetCode {
    /// The code in a Meet link, or `None` for any other link.
    #[must_use]
    pub fn from_link(link: &str) -> Option<Self> {
        if link.len() > MAX_LINK_BYTES || link.contains('\\') {
            return None;
        }
        let url = Url::parse(link.trim()).ok()?;
        let is_plain_https = url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none();
        if !is_plain_https || url.host_str() != Some(MEET_HOST) {
            return None;
        }
        let mut parts = url.path().split('/').filter(|part| !part.is_empty());
        let code = parts.next()?.to_ascii_lowercase();
        if parts.next().is_some() || !is_meet_code(&code) {
            return None;
        }
        Some(Self(code))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_meet_code(text: &str) -> bool {
    text.len() == 12
        && text.bytes().enumerate().all(|(index, byte)| {
            if index == 3 || index == 8 {
                byte == b'-'
            } else {
                byte.is_ascii_lowercase()
            }
        })
}
