import { cn, Tooltip } from "@lifefs/ui";
import { createContext, type ReactNode, useContext } from "react";
import type { CiteVerdict, CiteView, TranscriptLine } from "../client/schema";
import type { CiteTarget } from "./cite-target";
import { clockOf } from "./call-clock";
import type { SpeakerColour } from "./speaker-colours";

/** What the note's chips and owner headers read from the call: its lines and speaker colours. */
export interface CallLines {
  readonly lineOf: (seq: number) => TranscriptLine | undefined;
  readonly colours: ReadonlyMap<string, SpeakerColour>;
  readonly onCite: (cite: CiteTarget) => void;
}

const CallLinesContext = createContext<CallLines | null>(null);

export const CallLinesProvider = CallLinesContext.Provider;

export function useCallLines(): CallLines {
  const lines = useContext(CallLinesContext);
  if (lines === null) throw new Error("CallLinesContext: render inside NotePane");
  return lines;
}

/** How the quote check found the quote, in words, since the dashed border alone is not enough. */
function verdictWords(verdict: CiteVerdict): string {
  switch (verdict) {
    case "exact":
      return "Exact quote";
    case "neighbour":
      return "Exact quote, from the line beside this one";
    case "fuzzy":
      return "Approximate quote";
    case "moved":
      return "Found elsewhere in the call";
  }
}

function isApproximate(verdict: CiteVerdict): boolean {
  switch (verdict) {
    case "exact":
    case "neighbour":
      return false;
    case "fuzzy":
    case "moved":
      return true;
  }
}

/** Compares text ignoring case only, so a match never needs a lowercased copy of the line. */
const caseless = new Intl.Collator(undefined, { sensitivity: "accent", usage: "search" });

/**
 * Where `quote` starts in `text`, ignoring case, or -1. Each window is a slice of `text` as
 * it is: `toLowerCase` changes the length of some characters ("İ"), so its indexes drift.
 * A window is `quote.length` code units of the line, so a quote in another Unicode form than
 * the line (NFC "é" against NFD "e" plus an accent) has no window of the right length and
 * finds no match. That shows the line unmarked, never a wrong mark, so it is left as a limit.
 */
function quoteStart(text: string, quote: string): number {
  for (let start = 0; start + quote.length <= text.length; start += 1) {
    if (caseless.compare(text.slice(start, start + quote.length), quote) === 0) return start;
  }
  return -1;
}

/** The line with the quote marked. A quote the line does not hold shows the line as it is. */
function MarkedLine({ text, quote }: { readonly text: string; readonly quote: string }) {
  if (quote === "") return <>{text}</>;
  const start = quoteStart(text, quote);
  if (start < 0) return <>{text}</>;
  const end = start + quote.length;
  return (
    <>
      {text.slice(0, start)}
      <mark className="rounded-sm bg-accent-soft px-0.5 text-ink">{text.slice(start, end)}</mark>
      {text.slice(end)}
    </>
  );
}

function CitePreview({ cite, clock }: { readonly cite: CiteView; readonly clock: string }) {
  const { lineOf, colours } = useCallLines();
  const line = lineOf(cite.seq);
  const quoted: ReactNode =
    line === undefined ? (
      <mark className="rounded-sm bg-accent-soft px-0.5 text-ink">{cite.quote}</mark>
    ) : (
      <MarkedLine text={line.text} quote={cite.quote} />
    );
  const speaker = line?.speaker ?? null;
  return (
    <span className="flex max-w-60 flex-col gap-1 py-0.5 text-left">
      <span>
        {speaker === null ? null : (
          <span className={cn("font-semibold", colours.get(speaker)?.text)}>{speaker} </span>
        )}
        <span className="font-mono text-muted tabular-nums">{clock}</span>
      </span>
      <span>{quoted}</span>
      <span className="text-muted">
        {verdictWords(cite.verdict)} · click to open it in the transcript
      </span>
    </span>
  );
}

/** A citation's time. Hover or focus shows the cited line; a press opens it in the transcript. */
function CitationChip({ cite }: { readonly cite: CiteView }) {
  const { onCite } = useCallLines();
  const clock = clockOf(cite.start_ms);
  return (
    <Tooltip side="bottom" content={<CitePreview cite={cite} clock={clock} />}>
      <button
        type="button"
        aria-label={`Open the transcript at ${clock}`}
        onClick={() => {
          onCite({ seq: cite.seq, startMs: cite.start_ms });
        }}
        className={cn(
          "h-4.5 rounded-sm border border-transparent bg-tint px-1.5 font-mono text-caption leading-none text-muted tabular-nums",
          "transition-colors duration-(--duration-press) motion-reduce:transition-none",
          "hover:bg-accent-soft hover:text-accent focus-visible:bg-accent-soft focus-visible:text-accent",
          isApproximate(cite.verdict) && "border-dashed border-control",
        )}
      >
        {clock}
      </button>
    </Tooltip>
  );
}

/** A row's citations, or nothing for a row with none. */
export function CitationChips({ cites }: { readonly cites: readonly CiteView[] }) {
  if (cites.length === 0) return null;
  return (
    <span className="flex flex-wrap justify-end gap-1">
      {cites.map((cite, index) => (
        // A row's citations never reorder, and two may cite the same line.
        <CitationChip key={`${String(cite.seq)}-${String(index)}`} cite={cite} />
      ))}
    </span>
  );
}
