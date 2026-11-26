//! The records of `GET /media/purge-kept`, each with the title of its call.

use std::collections::HashMap;

use super::routes::CallMediaView;
use crate::api_error::ApiError;
use crate::app::AppState;
use crate::call_port::{CallId, call_failure};

/// The kept records, oldest first: the purge's while `is_purge_enabled`, and the video purge's
/// (decision 112) always, since the switch going off moves them back to finalized. A call with
/// no stored title has none in its view.
pub(super) async fn titled_kept(
    app: &AppState,
    is_purge_enabled: bool,
) -> Result<Vec<CallMediaView>, ApiError> {
    let mut records = if is_purge_enabled {
        app.media.media_purge_kept().await.map_err(call_failure)?
    } else {
        Vec::new()
    };
    records.extend(app.media.video_purge_kept().await.map_err(call_failure)?);
    records.sort_by_key(|record| record.media_at);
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
