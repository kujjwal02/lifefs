//! Opening an asset's video track for reading: the track loads on `AVFoundation`'s queue and the
//! reader starts over it.
//!
//! Unsafe code: `LoadedTrack` is sent from the loading queue to the thread that waits for it.
#![allow(unsafe_code)]

use std::sync::mpsc;
use std::time::Duration;

use cidre::{arc, av, ns};

use super::exception_reason;

const TRACK_LOAD_LIMIT: Duration = Duration::from_secs(10);

/// A track the asset handed over on its loading queue.
pub(super) struct LoadedTrack(pub(super) arc::R<av::AssetTrack>);

// SAFETY: the loading queue only hands the track over; this thread alone uses it after.
unsafe impl Send for LoadedTrack {}

/// A reader over the track, started. `None` settings hand frames over compressed.
pub(super) fn start_reader(
    asset: &av::UrlAsset,
    track: &av::AssetTrack,
    settings: Option<&ns::Dictionary<ns::String, ns::Id>>,
) -> Result<(arc::R<av::AssetReaderTrackOutput>, arc::R<av::AssetReader>), String> {
    let output =
        av::AssetReaderTrackOutput::with_track(track, settings).map_err(exception_reason)?;
    let mut reader =
        av::AssetReader::with_asset(asset).map_err(|error| error.localized_desc().to_string())?;
    reader.add_output(&output).map_err(exception_reason)?;
    match reader.start_reading() {
        Ok(true) => Ok((output, reader)),
        Ok(false) => Err(reader_error(&reader)),
        Err(exception) => Err(exception_reason(exception)),
    }
}

pub(super) fn load_video_track(asset: &av::UrlAsset) -> Result<LoadedTrack, String> {
    let (done, loaded) = mpsc::sync_channel(1);
    asset.load_tracks_with_media_type_block(av::MediaType::video(), move |tracks, error| {
        let outcome = match (tracks, error) {
            (Some(tracks), _) if !tracks.is_empty() => {
                tracks.get(0).map(LoadedTrack).map_err(exception_reason)
            }
            (_, Some(error)) => Err(error.localized_desc().to_string()),
            _ => Err("the file has no video track".to_owned()),
        };
        // The receiver is gone only once its wait timed out.
        let _unheard = done.try_send(outcome);
    });
    loaded
        .recv_timeout(TRACK_LOAD_LIMIT)
        .map_err(|_| "the video track did not load".to_owned())?
}

pub(super) fn reader_error(reader: &av::AssetReader) -> String {
    reader.error().map_or_else(
        || format!("status {:?}", reader.status()),
        |error| error.localized_desc().to_string(),
    )
}
