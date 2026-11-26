//! Deepgram's reply to a prerecorded request, read into utterances, or into words with the
//! language `multi` tagged each with.

use serde::Deserialize;

use crate::{SttError, SttProvider, TaggedWord, Utterance, Word};

#[derive(Deserialize)]
struct ListenReply {
    results: ListenResults,
}

#[derive(Deserialize)]
struct ListenResults {
    utterances: Option<Vec<ListenUtterance>>,
}

#[derive(Deserialize)]
struct ListenUtterance {
    start: f64,
    end: f64,
    transcript: String,
    speaker: Option<u32>,
    #[serde(default)]
    words: Vec<ListenWord>,
}

#[derive(Deserialize)]
struct ListenWord {
    word: String,
    start: f64,
    end: f64,
    punctuated_word: Option<String>,
    /// Present only when the request asked in `multi`.
    language: Option<String>,
}

fn unreadable(detail: String) -> SttError {
    SttError::UnreadableReply {
        provider: SttProvider::Deepgram.to_string(),
        detail,
    }
}

pub(crate) fn read_utterances(reply: &serde_json::Value) -> Result<Vec<Utterance>, SttError> {
    let reply = ListenReply::deserialize(reply)
        .map_err(|error| unreadable(crate::json_error_place(&error)))?;
    let utterances = reply
        .results
        .utterances
        .ok_or_else(|| unreadable("no results.utterances; the request asks for them".to_owned()))?;
    Ok(utterances
        .into_iter()
        .filter(|utterance| !utterance.transcript.trim().is_empty())
        .map(|utterance| Utterance {
            start_s: utterance.start,
            end_s: utterance.end.max(utterance.start),
            speaker: utterance.speaker,
            text: utterance.transcript,
            words: utterance
                .words
                .into_iter()
                .map(|word| Word {
                    start_s: word.start,
                    end_s: word.end.max(word.start),
                    text: word.punctuated_word.unwrap_or(word.word),
                })
                .collect(),
        })
        .collect())
}

/// Every word of a reply asked in `multi`, with its language tag.
///
/// # Errors
///
/// Returns `SttError::UnreadableReply` when the reply lacks a field or a word lacks its tag.
pub(crate) fn read_tagged_words(reply: &serde_json::Value) -> Result<Vec<TaggedWord>, SttError> {
    let reply = ListenReply::deserialize(reply)
        .map_err(|error| unreadable(crate::json_error_place(&error)))?;
    let utterances = reply
        .results
        .utterances
        .ok_or_else(|| unreadable("no results.utterances; the request asks for them".to_owned()))?;
    utterances
        .into_iter()
        .flat_map(|utterance| utterance.words)
        .map(|word| {
            let language = word.language.ok_or_else(|| {
                unreadable("a word has no language; the request asks in multi".to_owned())
            })?;
            Ok(TaggedWord {
                start_s: word.start,
                end_s: word.end.max(word.start),
                language,
            })
        })
        .collect()
}
