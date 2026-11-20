//! Deepgram's reply to a prerecorded request, read into utterances.

use serde::Deserialize;

use crate::{SttError, SttProvider, Utterance, Word};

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
