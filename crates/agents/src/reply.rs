//! Reads a reply into the caller's type, and words the repair turn when it does not fit.

use serde::de::DeserializeOwned;

/// One turn's reply: the schema-checked object when the runner gave one, else the text.
pub(crate) enum TurnReply {
    Structured(serde_json::Value),
    Text(String),
}

/// The reply as `T`, or why it is not one, with the path of the field. The problem text goes
/// back to the model only, never to a log: it can quote the reply.
pub(crate) fn parse<T: DeserializeOwned>(reply: TurnReply) -> Result<T, String> {
    let parsed = match reply {
        TurnReply::Structured(value) => serde_path_to_error::deserialize(value),
        TurnReply::Text(text) => serde_path_to_error::deserialize(
            &mut serde_json::Deserializer::from_str(outermost_object(&text)),
        ),
    };
    parsed.map_err(|error| format!("{}: {}", error.path(), error.inner()))
}

/// Models that cannot be held to a schema wrap the object in a code fence or a sentence, so the
/// text outside the outermost braces is ignored.
fn outermost_object(text: &str) -> &str {
    match (text.find('{'), text.rfind('}')) {
        (Some(start), Some(end)) if start < end => text.get(start..=end).unwrap_or(text),
        _ => text,
    }
}

pub(crate) fn repair_message(problem: &str) -> String {
    format!(
        "Your reply does not match the JSON schema: {problem}. Reply again with exactly one JSON \
         object that matches the schema. No prose, no Markdown, no code fence."
    )
}
