import { Badge } from "@lifefs/ui";
import { type RowStatus, rowStatusTone, rowStatusWord } from "./row-status";

/** A row's state in the one Settings vocabulary: glyph, word and tone from `RowStatus`. */
export function StatusBadge({ status }: { readonly status: RowStatus }) {
  return <Badge tone={rowStatusTone(status)}>{rowStatusWord(status)}</Badge>;
}
