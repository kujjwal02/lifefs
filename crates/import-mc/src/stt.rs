//! A call folder's `stt/`: saved Deepgram replies with the key they were asked with, and mc's
//! choice and coherence files. Each file is kept raw; replies also expose their cache key.

use std::path::Path;

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::digest::Sha256Digest;
use crate::error::ImportError;
use crate::files;
use crate::records::{ImportRecord, StemSide, SttArtifact, SttCacheKey, SttCacheRecord};
use crate::report::ProblemKind;
use crate::writer::Writer;

/// mc `transcribe::requests::SavedReply`, read for its key fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    dead_code,
    reason = "fields typed IgnoredAny are read only to accept the stored shape"
)]
struct SavedReply {
    request_key: String,
    cut: IgnoredAny,
    audio_sha256: String,
    /// Empty or absent in a reply saved before mc recorded it.
    #[serde(default)]
    samples_sha256: String,
    reply: IgnoredAny,
}

pub(crate) async fn stt_records<S>(
    writer: &mut Writer<'_, S>,
    stt_dir: &Path,
    call_folder: &str,
) -> Result<Vec<ImportRecord>, ImportError> {
    let mut records = Vec::new();
    for entry in files::entries_in(stt_dir).await? {
        let location = format!("calls/{call_folder}/stt/{}", entry.name);
        let artifact = if entry.is_dir {
            None
        } else {
            artifact_of(&entry.name)
        };
        let Some(artifact) = artifact else {
            writer
                .report
                .problem(location, ProblemKind::UnknownCallFile);
            continue;
        };
        let raw = files::read_text(&stt_dir.join(&entry.name)).await?;
        match cache_key(artifact, &raw) {
            Ok(cache_key) => records.push(ImportRecord::SttCacheEntry(SttCacheRecord {
                call_folder: call_folder.to_owned(),
                file_name: entry.name,
                artifact,
                cache_key,
                content_sha256: Sha256Digest::of(raw.as_bytes()),
                raw,
            })),
            Err(kind) => writer.report.problem(location, kind),
        }
    }
    Ok(records)
}

fn cache_key(artifact: SttArtifact, raw: &str) -> Result<Option<SttCacheKey>, ProblemKind> {
    match artifact {
        SttArtifact::WindowReply { .. } | SttArtifact::ClipReply { .. } => {
            let mut deserializer = serde_json::Deserializer::from_str(raw);
            let saved: SavedReply =
                serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
                    ProblemKind::UnexpectedShape {
                        at: error.path().to_string(),
                    }
                })?;
            let digest = |at: &str, hex: &str| {
                Sha256Digest::parse_hex(hex)
                    .map_err(|_| ProblemKind::UnexpectedShape { at: at.to_owned() })
            };
            let samples_sha256 = match saved.samples_sha256.as_str() {
                "" => None,
                hex => Some(digest("samples_sha256", hex)?),
            };
            Ok(Some(SttCacheKey {
                request_key: saved.request_key,
                samples_sha256,
                audio_sha256: digest("audio_sha256", &saved.audio_sha256)?,
            }))
        }
        SttArtifact::Choice | SttArtifact::Coherence => {
            serde_json::from_str::<serde_json::Value>(raw)
                .map(|_| None)
                .map_err(|_| ProblemKind::NotJson)
        }
    }
}

/// `w<NNN>-<side>.json`, `clips-<side>.json`, `choice.json` or `coherence.json`.
fn artifact_of(name: &str) -> Option<SttArtifact> {
    match name {
        "choice.json" => return Some(SttArtifact::Choice),
        "coherence.json" => return Some(SttArtifact::Coherence),
        _ => {}
    }
    let (head, side) = name.strip_suffix(".json")?.split_once('-')?;
    let side = match side {
        "mic" => StemSide::Mic,
        "remote" => StemSide::Remote,
        _ => return None,
    };
    if head == "clips" {
        return Some(SttArtifact::ClipReply { side });
    }
    let window = head.strip_prefix('w')?;
    if window.is_empty() || !window.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(SttArtifact::WindowReply {
        window: window.parse().ok()?,
        side,
    })
}
