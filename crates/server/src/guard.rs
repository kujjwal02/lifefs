//! The middleware on every route: it opens the request span, joins an inbound `traceparent`,
//! and authorizes the bearer token against [`ApiRoute::permits`], or the Drive stream's ticket
//! against the file its path names. Handlers read the [`Caller`] or the admitted stream it leaves
//! in the request extensions.

use std::collections::BTreeSet;

use axum::Extension;
use axum::extract::{Request, State};
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use lifefs_core::{DeviceId, TokenId, TokenScope};
use telemetry::trace::TraceId;
use tracing::Instrument as _;

use crate::access::{ApiRoute, Credential};
use crate::api_error::{ApiError, ErrorCode};
use crate::app::AppState;
use crate::bearer::presented_hash;
use crate::drive_stream::stream_route::admit;
use crate::store_port::StoreError;

/// Who called: the token that opened the route, read once per request.
#[derive(Debug, Clone)]
pub struct Caller {
    pub token: TokenId,
    pub device: Option<DeviceId>,
    /// The token's scopes, for the checks inside one route: an MCP tool, a chat's owner.
    pub scopes: BTreeSet<TokenScope>,
}

impl Caller {
    #[must_use]
    pub fn is_admin(&self) -> bool {
        self.scopes.contains(&TokenScope::Admin)
    }
}

const TRACEPARENT: &str = "traceparent";

pub async fn guard(
    State(route): State<ApiRoute>,
    Extension(app): Extension<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let inbound = request
        .headers()
        .get(TRACEPARENT)
        .and_then(|value| value.to_str().ok())
        .and_then(TraceId::from_traceparent);
    let span = telemetry::spans::http_request_span(route.method(), route.template(), inbound);
    async move {
        let response = match route.credential() {
            Credential::Bearer => match authorize(&app, route, request.headers()).await {
                Ok(caller) => {
                    request.extensions_mut().insert(caller);
                    next.run(request).await
                }
                Err(error) => error.into_response(),
            },
            Credential::StreamTicket => match admit(&app, request).await {
                Ok((admitted, mut request)) => {
                    request.extensions_mut().insert(admitted);
                    next.run(request).await
                }
                Err(error) => error.into_response(),
            },
        };
        tracing::Span::current().record("http.response.status_code", response.status().as_u16());
        response
    }
    .instrument(span)
    .await
}

async fn authorize(
    app: &AppState,
    route: ApiRoute,
    headers: &HeaderMap,
) -> Result<Caller, ApiError> {
    let presented = presented_hash(headers.get(axum::http::header::AUTHORIZATION))?;
    let token = app
        .store
        .active_token(&presented)
        .await
        .map_err(store_failure)?
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::Unauthenticated,
                "This token is unknown or revoked.",
            )
        })?;
    if !route.permits(&token.scopes) {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "This token's scopes do not open this route.",
        ));
    }
    Ok(Caller {
        token: token.id,
        device: token.device,
        scopes: token.scopes,
    })
}

/// Logs the failure kind and turns it into the client's error. No store message is sent.
pub fn store_failure(error: StoreError) -> ApiError {
    tracing::warn!(error.kind = error.kind(), "store call failed");
    match error {
        StoreError::Unreachable => {
            ApiError::new(ErrorCode::Unavailable, "The database cannot be reached.")
        }
        StoreError::LeaseLost | StoreError::RunTimeOver | StoreError::Internal => ApiError::new(
            ErrorCode::Internal,
            "The store failed. The server log has the kind.",
        ),
    }
}
