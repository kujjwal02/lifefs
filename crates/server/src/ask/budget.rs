//! Byte budgets that keep a chat inside the model's context: one cap per stored tool result and
//! one cap on the history each move sends.

use lifefs_store::{ChatStep, ChatStepKind};
use serde_json::{Value, json};

/// The largest tool result stored whole. A longer one is cut to this many bytes of its JSON
/// text and marked `truncated`, so the model knows to ask for less, such as a later page.
const MAX_TOOL_RESULT_BYTES: usize = 24 * 1024;

/// The most step JSON one move sends. About 64 thousand tokens, well under the context of every
/// Claude model, with room for the system prompt and the reply.
const MAX_HISTORY_BYTES: usize = 256 * 1024;

/// The stored body of a successful tool result.
#[must_use]
pub fn tool_result_body(tool: &str, result: &Value) -> Value {
    let text = result.to_string();
    if text.len() <= MAX_TOOL_RESULT_BYTES {
        return json!({ "tool": tool, "truncated": false, "result": result });
    }
    let mut end = MAX_TOOL_RESULT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    json!({
        "tool": tool,
        "truncated": true,
        "result_prefix": text.get(..end).unwrap_or_default(),
    })
}

/// The current turn from its question on, then the newest older steps that fit
/// [`MAX_HISTORY_BYTES`], oldest first. The question always goes, so the model knows what it
/// answers. When older steps are left out, the first entry says how many.
#[must_use]
pub fn history(steps: &[ChatStep]) -> Vec<Value> {
    let entry = |step: &ChatStep| json!({ "kind": step.kind.as_str(), "body": step.body });
    let question_index = steps
        .iter()
        .rposition(|step| step.kind == ChatStepKind::Question)
        .unwrap_or(0);
    let (older, current) = steps.split_at(question_index);
    let mut kept: Vec<Value> = current.iter().rev().map(entry).collect();
    let mut byte_count = kept
        .iter()
        .map(|kept_entry| kept_entry.to_string().len())
        .sum::<usize>();
    for step in older.iter().rev() {
        let older_entry = entry(step);
        let entry_bytes = older_entry.to_string().len();
        if byte_count.saturating_add(entry_bytes) > MAX_HISTORY_BYTES {
            break;
        }
        byte_count = byte_count.saturating_add(entry_bytes);
        kept.push(older_entry);
    }
    let omitted_count = steps.len().saturating_sub(kept.len());
    if omitted_count > 0 {
        kept.push(json!({ "kind": "omitted", "body": { "step_count": omitted_count } }));
    }
    kept.reverse();
    kept
}
