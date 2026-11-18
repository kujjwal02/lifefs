//! Maps the stored records onto the projector's `NoteModel`: checked notes keep only what the
//! note shows (segment and start of each citation), and the calendar record gives the title and
//! invitees.

use lifefs_extraction::{CheckedCitation, CheckedNotes};
use lifefs_projector as projector;
use lifefs_store::CalendarMatchRecord;

pub(crate) fn calendar_match(record: Option<CalendarMatchRecord>) -> projector::CalendarMatch {
    let event = match record {
        Some(CalendarMatchRecord::Matched {
            title,
            invited_names,
            ..
        }) => Some(projector::CalendarEvent {
            title,
            invited_names,
        }),
        Some(CalendarMatchRecord::Unmatched(_)) | None => None,
    };
    projector::CalendarMatch { event }
}

/// `provider_label` is `<runner>/<model>`, as mc wrote it.
pub(crate) fn extracted_notes(notes: CheckedNotes) -> projector::ExtractedNotes {
    projector::ExtractedNotes {
        summary: notes.summary,
        decisions: notes
            .decisions
            .into_iter()
            .map(|decision| projector::Decision {
                decision: decision.decision,
                citations: citations(decision.citations),
            })
            .collect(),
        action_items: notes
            .action_items
            .into_iter()
            .map(|item| projector::ActionItem {
                task: item.task,
                owner: item.owner,
                due: item.due,
                citations: citations(item.citations),
            })
            .collect(),
        open_questions: notes
            .open_questions
            .into_iter()
            .map(|question| projector::OpenQuestion {
                question: question.question,
                citations: citations(question.citations),
            })
            .collect(),
        my_commitments: notes
            .my_commitments
            .into_iter()
            .map(|commitment| projector::Commitment {
                task: commitment.task,
                recipient: commitment.recipient,
                due: commitment.due,
                strength: strength(commitment.strength),
                citations: citations(commitment.citations),
            })
            .collect(),
        caption_fixes: notes
            .caption_fixes
            .into_iter()
            .map(|fix| projector::CaptionFix {
                heard: fix.heard,
                likely: fix.likely,
                is_unsure: fix.is_unsure,
                citations: citations(fix.citations),
            })
            .collect(),
    }
}

fn citations(checked: Vec<CheckedCitation>) -> Vec<projector::Citation> {
    checked
        .into_iter()
        .map(|citation| projector::Citation {
            segment_id: citation.segment_id,
            start_s: citation.start_s,
        })
        .collect()
}

fn strength(strength: lifefs_extraction::CommitmentStrength) -> projector::CommitmentStrength {
    match strength {
        lifefs_extraction::CommitmentStrength::Committed => {
            projector::CommitmentStrength::Committed
        }
        lifefs_extraction::CommitmentStrength::Hedged => projector::CommitmentStrength::Hedged,
        lifefs_extraction::CommitmentStrength::Aspirational => {
            projector::CommitmentStrength::Aspirational
        }
    }
}
