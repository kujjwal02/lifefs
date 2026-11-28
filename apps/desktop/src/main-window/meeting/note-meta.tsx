import { Badge } from "@lifefs/ui";
import { useShownTimes } from "../../shell/shown-zone";
import type { QuoteTally } from "../client/schema";

function plural(count: number, one: string, many: string): string {
  return `${String(count)} ${count === 1 ? one : many}`;
}

/** The quote check's result: how many quotes match the transcript word for word or nearby. */
function QuoteBadge({ quotes }: { readonly quotes: QuoteTally }) {
  const matched = quotes.exact + quotes.neighbour;
  const total = matched + quotes.fuzzy + quotes.moved + quotes.failed;
  if (total === 0) return null;
  const words = `${String(matched)} of ${plural(total, "quote", "quotes")} match`;
  if (matched === total) return <Badge tone="success">{words}</Badge>;
  const loose = [
    quotes.fuzzy === 0 ? null : `${String(quotes.fuzzy)} approximate`,
    quotes.moved === 0 ? null : `${String(quotes.moved)} found elsewhere`,
  ].filter((part) => part !== null);
  return (
    <>
      <Badge tone="warning">{words}</Badge>
      {loose.length === 0 ? null : <span>{loose.join(", ")}</span>}
    </>
  );
}

/** Items the quote check removed because none of their quotes is in the transcript. */
function DroppedItems({ count }: { readonly count: number }) {
  if (count === 0) return null;
  return (
    <span className="text-warning">
      <span aria-hidden>⊘ </span>
      {plural(count, "item", "items")} left out: their quotes were not found
    </span>
  );
}

/** When the notes were made, in the shown zone, and the quote check's result when there is one. */
export function NoteMeta({
  madeAt,
  quotes = null,
}: {
  readonly madeAt: string;
  readonly quotes?: QuoteTally | null;
}) {
  const times = useShownTimes();
  return (
    <div className="mb-4 flex flex-wrap items-center gap-2 text-caption text-muted">
      <span>Made {times.dayClock(madeAt)}</span>
      {quotes === null ? null : <QuoteBadge quotes={quotes} />}
      {quotes === null ? null : <DroppedItems count={quotes.dropped_item_count} />}
    </div>
  );
}
