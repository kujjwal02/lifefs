//! The verdict on one parsed reply: the reply check, the repair rules for its turn, and the
//! quote check. Ported from meeting-capture `crates/pipeline/src/extraction/reply.rs`. The
//! runner parses the reply into `MeetingNotes` and repairs a reply that does not parse, so
//! this module starts from parsed notes.

use crate::Extraction;
use crate::notes::{CaptionFix, CheckedNotes, Citation, MeetingNotes};
use crate::prompt::Prompt;
use crate::quotes::{self, QuoteCheck};

// Long enough for any real summary; a longer one means the model is writing an essay.
const MAX_SUMMARY_CHARS: usize = 1500;
// 15 words of long Hinglish words still fit.
const MAX_QUOTE_CHARS: usize = 200;

/// Whether the model gets another turn to fix this reply.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Turn {
    /// A repair turn can follow, so every fixable error goes back to the model.
    CanRepair,
    /// No turn follows: bad caption fixes and quotes not in the transcript are dropped instead.
    Last,
}

/// What to do with one reply.
#[derive(Debug)]
pub(crate) enum ReplyVerdict {
    /// The notes with failed citations dropped, and the verdict on every citation.
    Accepted(AcceptedReply),
    /// Send these errors back for another try. Only a `Turn::CanRepair` reply gets this.
    Repair { errors: Vec<String> },
    /// No notes from this reply. Only a `Turn::Last` reply gets this.
    Rejected { errors: Vec<String> },
}

#[derive(Debug)]
pub(crate) struct AcceptedReply {
    pub notes: CheckedNotes,
    pub quote_checks: Vec<QuoteCheck>,
    /// Items left with no found citation, and caption fixes whose lines lack the heard words.
    pub dropped_item_count: usize,
    /// Caption fixes the last turn dropped for a rule error.
    pub dropped_caption_fix_count: usize,
}

/// Judges a reply saved from an earlier run as the last turn: no repair follows, so a bad
/// caption fix or a quote not in the transcript is dropped. For `lifefs extract --reply`.
///
/// # Errors
/// The reply errors, each with its path, when the reply does not fit the transcript.
pub fn judge_saved_reply(notes: MeetingNotes, prompt: &Prompt) -> Result<Extraction, Vec<String>> {
    match judge(notes, prompt, Turn::Last) {
        ReplyVerdict::Accepted(accepted) => Ok(Extraction {
            notes: accepted.notes,
            quote_checks: accepted.quote_checks,
            dropped_item_count: accepted.dropped_item_count,
            dropped_caption_fix_count: accepted.dropped_caption_fix_count,
        }),
        ReplyVerdict::Repair { errors } | ReplyVerdict::Rejected { errors } => Err(errors),
    }
}

pub(crate) fn judge(mut notes: MeetingNotes, prompt: &Prompt, turn: Turn) -> ReplyVerdict {
    let mut errors = reply_errors(&notes, prompt);
    let mut dropped_caption_fix_count = 0;
    match turn {
        Turn::CanRepair => {
            errors.extend(caption_fix_errors(&notes, prompt));
            if errors.is_empty() {
                errors = quotes::missing_quotes(&notes, prompt);
            }
        }
        // The notes stand without a bad caption fix, so the last reply drops it rather than
        // fail.
        Turn::Last => dropped_caption_fix_count = drop_bad_caption_fixes(&mut notes, prompt),
    }
    if errors.is_empty() {
        return keep_checked(notes, prompt, dropped_caption_fix_count);
    }
    match turn {
        Turn::CanRepair => ReplyVerdict::Repair { errors },
        Turn::Last => ReplyVerdict::Rejected { errors },
    }
}

// A reply is kept with its failed quotes dropped, unless that drops most items.
fn keep_checked(
    notes: MeetingNotes,
    prompt: &Prompt,
    dropped_caption_fix_count: usize,
) -> ReplyVerdict {
    let quote_checks = quotes::check_quotes(&notes, prompt);
    let item_count = notes.item_count();
    let (checked, dropped_item_count) = quotes::keep_found(notes, prompt);
    let lost_count = item_count.saturating_sub(checked.item_count());
    if lost_count * 2 > item_count {
        return ReplyVerdict::Rejected {
            errors: vec![format!(
                "{lost_count} of {item_count} items cite only quotes that are not in the transcript"
            )],
        };
    }
    ReplyVerdict::Accepted(AcceptedReply {
        notes: checked,
        quote_checks,
        dropped_item_count,
        dropped_caption_fix_count,
    })
}

/// Everything wrong with a parsed reply outside `caption_fixes`, each with its path.
fn reply_errors(notes: &MeetingNotes, prompt: &Prompt) -> Vec<String> {
    let mut errors = Vec::new();
    if notes.summary.trim().is_empty() {
        errors.push("summary must not be empty".to_owned());
    }
    if notes.summary.chars().count() > MAX_SUMMARY_CHARS {
        errors.push(format!(
            "summary must be at most {MAX_SUMMARY_CHARS} characters"
        ));
    }
    for (path, text, citations) in item_texts(notes) {
        errors.extend(item_errors(&path, text, citations, prompt));
    }
    for (index, item) in notes.action_items.iter().enumerate() {
        if let Some(owner) = item
            .owner
            .as_deref()
            .filter(|owner| !owner.trim().is_empty())
            && !prompt.is_on_roster(owner)
        {
            errors.push(format!(
                "action_items[{index}].owner {owner:?} is not on the speaker roster; use a roster name or null"
            ));
        }
    }
    errors
}

/// Each item outside `caption_fixes` as its path, its text and its citations.
fn item_texts(notes: &MeetingNotes) -> Vec<(String, &str, &[Citation])> {
    let mut items: Vec<(String, &str, &[Citation])> = Vec::new();
    for (index, item) in notes.decisions.iter().enumerate() {
        items.push((
            format!("decisions[{index}]"),
            &item.decision,
            &item.citations,
        ));
    }
    for (index, item) in notes.action_items.iter().enumerate() {
        items.push((
            format!("action_items[{index}]"),
            &item.task,
            &item.citations,
        ));
    }
    for (index, item) in notes.open_questions.iter().enumerate() {
        items.push((
            format!("open_questions[{index}]"),
            &item.question,
            &item.citations,
        ));
    }
    for (index, item) in notes.my_commitments.iter().enumerate() {
        items.push((
            format!("my_commitments[{index}]"),
            &item.task,
            &item.citations,
        ));
    }
    items
}

/// Everything wrong with the reply's `caption_fixes`, each with its path. Kept apart from
/// `reply_errors`, since the notes stand without a bad guess.
fn caption_fix_errors(notes: &MeetingNotes, prompt: &Prompt) -> Vec<String> {
    notes
        .caption_fixes
        .iter()
        .enumerate()
        .flat_map(|(index, fix)| fix_errors(index, fix, prompt))
        .collect()
}

/// Removes each caption fix with an error and returns how many went.
fn drop_bad_caption_fixes(notes: &mut MeetingNotes, prompt: &Prompt) -> usize {
    let offered_count = notes.caption_fixes.len();
    let mut index = 0;
    notes.caption_fixes.retain(|fix| {
        let is_good = fix_errors(index, fix, prompt).is_empty();
        index += 1;
        is_good
    });
    offered_count - notes.caption_fixes.len()
}

fn item_errors(path: &str, text: &str, citations: &[Citation], prompt: &Prompt) -> Vec<String> {
    let mut errors = Vec::new();
    if text.trim().is_empty() {
        errors.push(format!("{path}: the text must not be empty"));
    }
    if citations.is_empty() {
        errors.push(format!("{path}.citations must have at least one citation"));
    }
    for (index, citation) in citations.iter().enumerate() {
        let path = format!("{path}.citations[{index}]");
        if !prompt.has_segment(citation.segment_id) {
            errors.push(format!(
                "{path}.segment_id {} is not a line in the transcript",
                citation.segment_id
            ));
        }
        let quote_chars = citation.quote.chars().count();
        if citation.quote.trim().is_empty() || quote_chars > MAX_QUOTE_CHARS {
            errors.push(format!(
                "{path}.quote must be 3 to 15 words copied from the line"
            ));
        }
    }
    errors
}

fn fix_errors(index: usize, fix: &CaptionFix, prompt: &Prompt) -> Vec<String> {
    let path = format!("caption_fixes[{index}]");
    let mut errors = item_errors(&path, &fix.heard, &fix.citations, prompt);
    if fix.likely.trim().is_empty() || quotes::same_words(&fix.heard, &fix.likely) {
        errors.push(format!(
            "{path}.likely must be your guess at the words, different from heard"
        ));
    }
    if fix.likely.chars().count() > MAX_QUOTE_CHARS {
        errors.push(format!(
            "{path}.likely must be at most {MAX_QUOTE_CHARS} characters"
        ));
    }
    if fix.likely.contains(['(', ')', '?']) {
        errors.push(format!(
            "{path}.likely must be one guess with no comment; set is_unsure for doubt"
        ));
    }
    for (citation_index, citation) in fix.citations.iter().enumerate() {
        if !quotes::quote_holds(&citation.quote, &fix.heard) {
            errors.push(format!(
                "{path}.citations[{citation_index}].quote must contain the heard words {:?}",
                fix.heard
            ));
        }
    }
    errors
}
