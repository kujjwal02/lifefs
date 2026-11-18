//! The quote check: finds each cited quote in the transcript and points the citation at it.
//! Ported from meeting-capture `crates/pipeline/src/extraction/citations.rs`. The matching rules
//! are unchanged; lifefs adds a verdict for a failed quote, so every citation gets one.

use serde::{Deserialize, Serialize};

use crate::notes::{
    ActionItem, CaptionFix, CheckedCitation, CheckedNotes, Citation, CitationVerdict, Commitment,
    Decision, MeetingNotes, OpenQuestion,
};
use crate::prompt::Prompt;
use crate::words::{best_segment, coverage, holds_phrase, words};

/// The verdict on one quote: exactly one of five. Every verdict but `Failed` names the
/// transcript segment that holds the quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum QuoteVerdict {
    /// Word for word in the cited line.
    Exact { segment_id: u32 },
    /// Word for word in the line just before or after the cited one.
    Neighbour { segment_id: u32 },
    /// At least `MIN_FUZZY_COVERAGE` of its words in the cited line or a neighbour.
    Fuzzy { segment_id: u32 },
    /// Found elsewhere in the call, exactly or fuzzily.
    Moved { segment_id: u32 },
    /// Found nowhere. The citation is dropped from the notes.
    Failed,
}

impl QuoteVerdict {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Exact { .. } => "exact",
            Self::Neighbour { .. } => "neighbour",
            Self::Fuzzy { .. } => "fuzzy",
            Self::Moved { .. } => "moved",
            Self::Failed => "failed",
        }
    }

    fn found(verdict: CitationVerdict, segment_id: u32) -> Self {
        match verdict {
            CitationVerdict::Exact => Self::Exact { segment_id },
            CitationVerdict::Neighbour => Self::Neighbour { segment_id },
            CitationVerdict::Fuzzy => Self::Fuzzy { segment_id },
            CitationVerdict::Moved => Self::Moved { segment_id },
        }
    }
}

/// One citation of the accepted reply and its verdict. Holds the quote, so it is stored, never
/// logged.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuoteCheck {
    /// Where the citation sits in the reply, such as `decisions[0].citations[1]`.
    pub path: String,
    /// The line the model cited.
    pub cited_segment_id: u32,
    pub quote: String,
    #[serde(flatten)]
    pub verdict: QuoteVerdict,
}

// Accepts a dropped stutter ("I'll probably I'll share" quoted as "I'll probably share") and
// rejects a paraphrase. Tune on the first five real meetings.
const MIN_FUZZY_COVERAGE: f64 = 0.75;
// Two words match by chance too often to accept anything but an exact match.
const MIN_FUZZY_WORDS: usize = 3;

/// Every item's citations with the item's path, in reply order.
fn cited_items<'a>(notes: &'a MeetingNotes) -> Vec<(String, &'a [Citation])> {
    let mut items: Vec<(String, &'a [Citation])> = Vec::new();
    let mut add = |field: &str, citations: Vec<&'a [Citation]>| {
        for (index, citations) in citations.into_iter().enumerate() {
            items.push((format!("{field}[{index}]"), citations));
        }
    };
    add(
        "decisions",
        notes
            .decisions
            .iter()
            .map(|item| item.citations.as_slice())
            .collect(),
    );
    add(
        "action_items",
        notes
            .action_items
            .iter()
            .map(|item| item.citations.as_slice())
            .collect(),
    );
    add(
        "open_questions",
        notes
            .open_questions
            .iter()
            .map(|item| item.citations.as_slice())
            .collect(),
    );
    add(
        "my_commitments",
        notes
            .my_commitments
            .iter()
            .map(|item| item.citations.as_slice())
            .collect(),
    );
    add(
        "caption_fixes",
        notes
            .caption_fixes
            .iter()
            .map(|fix| fix.citations.as_slice())
            .collect(),
    );
    items
}

/// One error per citation whose quote is not in the transcript, for a repair turn.
pub(crate) fn missing_quotes(notes: &MeetingNotes, prompt: &Prompt) -> Vec<String> {
    let checker = Checker::new(prompt);
    let mut errors = Vec::new();
    for (path, citations) in cited_items(notes) {
        for (index, citation) in citations.iter().enumerate() {
            if checker.locate(citation).is_none() {
                errors.push(format!(
                    "{path}.citations[{index}].quote is not in the transcript; copy 3 to 15 words exactly as line {} has them",
                    citation.segment_id
                ));
            }
        }
    }
    errors
}

/// The verdict on every citation of `notes`, in reply order, with no change to the notes.
#[must_use]
pub fn check_quotes(notes: &MeetingNotes, prompt: &Prompt) -> Vec<QuoteCheck> {
    let checker = Checker::new(prompt);
    let mut checks = Vec::new();
    for (path, citations) in cited_items(notes) {
        for (index, citation) in citations.iter().enumerate() {
            checks.push(QuoteCheck {
                path: format!("{path}.citations[{index}]"),
                cited_segment_id: citation.segment_id,
                quote: citation.quote.clone(),
                verdict: checker
                    .checked(citation)
                    .map_or(QuoteVerdict::Failed, |checked| {
                        QuoteVerdict::found(checked.verdict, checked.segment_id)
                    }),
            });
        }
    }
    checks
}

/// Whether `quote` holds the words of `heard` in order, compared as the quote check compares.
pub(crate) fn quote_holds(quote: &str, heard: &str) -> bool {
    holds_phrase(&words(quote), &words(heard))
}

/// Whether two texts have the same words, compared as the quote check compares.
pub(crate) fn same_words(left: &str, right: &str) -> bool {
    words(left) == words(right)
}

/// The notes with each citation pointed at its segment. Failed citations are dropped, and so
/// is an item left with none. Returns the count of dropped items too.
pub(crate) fn keep_found(notes: MeetingNotes, prompt: &Prompt) -> (CheckedNotes, usize) {
    let checker = Checker::new(prompt);
    let offered_count = notes.item_count() + notes.caption_fixes.len();
    let kept_notes = MeetingNotes {
        summary: notes.summary,
        decisions: notes
            .decisions
            .into_iter()
            .filter_map(|item| checker.keep_decision(item))
            .collect(),
        action_items: notes
            .action_items
            .into_iter()
            .filter_map(|item| checker.keep_action_item(item))
            .collect(),
        open_questions: notes
            .open_questions
            .into_iter()
            .filter_map(|item| checker.keep_open_question(item))
            .collect(),
        my_commitments: notes
            .my_commitments
            .into_iter()
            .filter_map(|item| checker.keep_commitment(item))
            .collect(),
        caption_fixes: notes
            .caption_fixes
            .into_iter()
            .filter_map(|fix| checker.keep_caption_fix(fix))
            .collect(),
    };
    let kept_count = kept_notes.item_count() + kept_notes.caption_fixes.len();
    (kept_notes, offered_count.saturating_sub(kept_count))
}

impl Checker<'_> {
    /// The found citations, or `None` when none was found and the item must go.
    fn keep(&self, citations: &[Citation]) -> Option<Vec<CheckedCitation>> {
        let kept: Vec<CheckedCitation> = citations
            .iter()
            .filter_map(|citation| self.checked(citation))
            .collect();
        (!kept.is_empty()).then_some(kept)
    }

    fn keep_decision(&self, item: Decision) -> Option<Decision<CheckedCitation>> {
        Some(Decision {
            citations: self.keep(&item.citations)?,
            decision: item.decision,
        })
    }

    fn keep_action_item(&self, item: ActionItem) -> Option<ActionItem<CheckedCitation>> {
        Some(ActionItem {
            citations: self.keep(&item.citations)?,
            task: item.task,
            owner: present(item.owner),
            due: present(item.due),
        })
    }

    fn keep_open_question(&self, item: OpenQuestion) -> Option<OpenQuestion<CheckedCitation>> {
        Some(OpenQuestion {
            citations: self.keep(&item.citations)?,
            question: item.question,
        })
    }

    fn keep_commitment(&self, item: Commitment) -> Option<Commitment<CheckedCitation>> {
        Some(Commitment {
            citations: self.keep(&item.citations)?,
            task: item.task,
            recipient: present(item.recipient),
            due: present(item.due),
            strength: item.strength,
        })
    }

    fn keep_caption_fix(&self, fix: CaptionFix) -> Option<CaptionFix<CheckedCitation>> {
        // A fuzzy or moved match can land on a line without the heard words, and then nothing
        // proves the captions said them.
        let heard = words(&fix.heard);
        let citations: Vec<CheckedCitation> = self
            .keep(&fix.citations)?
            .into_iter()
            .filter(|citation| self.line_holds(citation.segment_id, &heard))
            .collect();
        if citations.is_empty() {
            return None;
        }
        Some(CaptionFix {
            citations,
            heard: fix.heard,
            likely: fix.likely,
            is_unsure: fix.is_unsure,
        })
    }
}

struct Checker<'a> {
    prompt: &'a Prompt,
    // Each line's words, normalised once.
    line_words: Vec<Vec<String>>,
}

impl<'a> Checker<'a> {
    fn new(prompt: &'a Prompt) -> Self {
        Self {
            prompt,
            line_words: prompt
                .lines()
                .iter()
                .map(|line| words(&line.text))
                .collect(),
        }
    }

    fn line(&self, index: usize) -> &[String] {
        self.line_words.get(index).map_or(&[], Vec::as_slice)
    }

    fn checked(&self, citation: &Citation) -> Option<CheckedCitation> {
        let (verdict, line_index) = self.locate(citation)?;
        let line = self.prompt.lines().get(line_index)?;
        let segment = best_segment(&line.segments, &words(&citation.quote))?;
        Some(CheckedCitation {
            segment_id: segment.id,
            start_s: segment.start_s,
            quote: citation.quote.clone(),
            verdict,
        })
    }

    fn locate(&self, citation: &Citation) -> Option<(CitationVerdict, usize)> {
        let quote = words(&citation.quote);
        if quote.is_empty() {
            return None;
        }
        let is_fuzzy_allowed = quote.len() >= MIN_FUZZY_WORDS;
        // A word or two occurs by chance in most lines, so a short quote counts only as a whole
        // line, such as "Agreed".
        let contains = |index: usize| {
            let line = self.line(index);
            if is_fuzzy_allowed {
                holds_phrase(line, &quote)
            } else {
                line == quote.as_slice()
            }
        };
        let line_count = self.line_words.len();

        if let Some(cited) = self.prompt.line_index(citation.segment_id) {
            let neighbours = [
                cited.checked_sub(1),
                cited.checked_add(1).filter(|&next| next < line_count),
            ];
            if contains(cited) {
                return Some((CitationVerdict::Exact, cited));
            }
            if let Some(index) = neighbours
                .into_iter()
                .flatten()
                .find(|&index| contains(index))
            {
                return Some((CitationVerdict::Neighbour, index));
            }
            if is_fuzzy_allowed {
                let nearby = std::iter::once(cited).chain(neighbours.into_iter().flatten());
                if let Some(index) = self.best_coverage(&quote, nearby) {
                    return Some((CitationVerdict::Fuzzy, index));
                }
            }
        }
        if let Some(index) = (0..line_count).find(|&index| contains(index)) {
            return Some((CitationVerdict::Moved, index));
        }
        if is_fuzzy_allowed {
            return self
                .best_coverage(&quote, 0..line_count)
                .map(|index| (CitationVerdict::Moved, index));
        }
        None
    }

    /// Whether the line that holds segment `segment_id` has `phrase`, whole words in order.
    fn line_holds(&self, segment_id: u32, phrase: &[String]) -> bool {
        self.prompt
            .line_index(segment_id)
            .is_some_and(|index| holds_phrase(self.line(index), phrase))
    }

    /// The line among `candidates` that covers most of the quote, if any reaches the threshold.
    fn best_coverage(
        &self,
        quote: &[String],
        candidates: impl Iterator<Item = usize>,
    ) -> Option<usize> {
        candidates
            .map(|index| (index, coverage(quote, self.line(index))))
            .filter(|&(_, covered)| covered >= MIN_FUZZY_COVERAGE)
            .max_by(|left, right| left.1.total_cmp(&right.1))
            .map(|(index, _)| index)
    }
}

// Models told to send null for an unknown owner or date sometimes send "" instead.
fn present(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
}
