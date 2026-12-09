// The spoken script. Each sentence is distinct so a caption match cannot come from another one.
// Part 0 plays before the bot leaves, part 1 after it rejoins. No word has a British and an
// American spelling: Meet captions in American spelling ("harbour" came back "harbor"). No
// number is spoken: Meet writes some as digits ("at ten" came back "at 10").
export const SCRIPT_PARTS: readonly (readonly string[])[] = [
  [
    "The river survey starts on Monday morning.",
    "Priya will confirm the budget with finance by Thursday.",
    "We decided to keep the pilot limited to two warehouses.",
  ],
  [
    "Marcus owns the vendor contract review.",
    "The risk register needs a new entry about delayed shipments.",
    "Let us meet again next Wednesday morning.",
  ],
];

const SCRIPT_SENTENCES: readonly string[] = SCRIPT_PARTS.flat();

// Captions drop case and punctuation, so both sides are compared in this form.
function normaliseSpeech(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s]/gu, " ")
    .replace(/\s+/g, " ")
    .trim();
}

// The spoken words of a note's transcript, in order. Meet breaks captions at pauses, not at
// sentence ends, so one sentence can span two lines; each line's time, speaker and block ref go,
// and the lines are joined.
function spokenWords(noteText: string): string {
  const transcript = noteText.split(/^## Transcript$/m)[1] ?? "";
  return transcript
    .split("\n")
    .map((line) => /^\*\*\[[\d:]+\] [^*]*:\*\* (.*?)(?: \^s\d+)?$/.exec(line.trim())?.[1])
    .filter((words): words is string => words !== undefined)
    .join(" ");
}

export function missingSentences(noteText: string): string[] {
  const haystack = normaliseSpeech(spokenWords(noteText));
  return SCRIPT_SENTENCES.filter((sentence) => !haystack.includes(normaliseSpeech(sentence)));
}
