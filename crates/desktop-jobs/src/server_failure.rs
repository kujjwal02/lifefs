//! Why a request from the job host to the lifefs server got no usable reply: the Drive grant and
//! the caption question. It holds no URL, token or reply body, so it can be logged.

/// Why a server request got no usable reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerFailure {
    /// The server answered with this failure status, other than 401 and 403.
    Status(u16),
    /// The server did not answer within the request's timeout.
    Timeout,
    /// No connection to the server: it is down, or the Mac is offline.
    Connect,
    /// The reply did not read as the route's reply, as from a server of another version.
    Decode,
    /// The request failed another way, such as a reply cut off mid-body.
    Request,
}

impl ServerFailure {
    /// The failure a `reqwest` error stands for.
    pub(crate) fn of(error: &reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_connect() {
            Self::Connect
        } else if error.is_decode() {
            Self::Decode
        } else {
            Self::Request
        }
    }

    /// The registry's `error.type` value.
    #[must_use]
    pub(crate) const fn error_type(self) -> &'static str {
        match self {
            Self::Status(_) => "status",
            Self::Timeout => "timeout",
            Self::Connect => "connect",
            Self::Decode => "decode",
            Self::Request => "request",
        }
    }

    /// The registry's `http.response.status_code` value, when the server answered.
    #[must_use]
    pub(crate) const fn status_code(self) -> Option<u16> {
        match self {
            Self::Status(code) => Some(code),
            Self::Timeout | Self::Connect | Self::Decode | Self::Request => None,
        }
    }

    /// Whether the server was out of reach or overloaded, so the same request works once it is
    /// back, with no change on this Mac.
    #[must_use]
    pub(crate) const fn is_server_down(self) -> bool {
        match self {
            // A gateway or an overloaded server; a 500 is a fault inside the server, which a wait
            // does not clear.
            Self::Status(code) => matches!(code, 502..=504),
            Self::Timeout | Self::Connect => true,
            Self::Decode | Self::Request => false,
        }
    }
}

impl std::fmt::Display for ServerFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status(code) => write!(formatter, "the server answered {code}"),
            Self::Timeout => formatter.write_str("the server did not answer in time"),
            Self::Connect => formatter.write_str("the server could not be reached"),
            Self::Decode => formatter.write_str("the server's reply did not read"),
            Self::Request => formatter.write_str("the request failed"),
        }
    }
}
