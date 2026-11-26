//! The records of `GET /media/purge-kept`, each with the title of its call.

use std::collections::HashMap;

use super::routes::CallMediaView;
use crate::api_error::ApiError;
use crate::app::AppState;
use crate::call_port::{CallId, call_failure};

/// The kept records, oldest first. A call with no stored title has none in its view.
pub(super) async fn titled_kept(app: &AppState) -> Result<Vec<CallMediaView>, ApiError> {
    let records = app.media.media_purge_kept().await.map_err(call_failure)?;
    let call_ids: Vec<CallId> = records.iter().map(|record| record.call_id).collect();
    let mut titles: HashMap<CallId, String> = app
        .media
        .call_titles(&call_ids)
        .await
        .map_err(call_failure)?
        .into_iter()
        .collect();
    Ok(records
        .into_iter()
        .map(|record| {
            let title = titles.remove(&record.call_id);
            CallMediaView {
                title,
                ..CallMediaView::from(record)
            }
        })
        .collect())
}
