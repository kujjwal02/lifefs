// The spoken script. Each sentence is distinct so a caption match cannot come from another one.
// Part 0 plays before the bot leaves, part 1 after it rejoins.
export const SCRIPT_PARTS: readonly (readonly string[])[] = [
  [
    "The harbour survey starts on Monday morning.",
    "Priya will confirm the budget with finance by Thursday.",
    "We decided to keep the pilot limited to two warehouses.",
  ],
  [
    "Marcus owns the vendor contract review.",
    "The risk register needs a new entry about delayed shipments.",
    "Let us meet again next Wednesday at ten.",
  ],
];

export const SCRIPT_SENTENCES: readonly string[] = SCRIPT_PARTS.flat();

// Captions drop case and punctuation, so both sides are compared in this form.
export function normaliseSpeech(text: string): string {
  return text
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s]/gu, " ")
    .replace(/\s+/g, " ")
    .trim();
}

export function missingSentences(transcript: string): string[] {
  const haystack = normaliseSpeech(transcript);
  return SCRIPT_SENTENCES.filter((sentence) => !haystack.includes(normaliseSpeech(sentence)));
}
