// A status badge inside a polite live region, so a screen reader hears the change. The region
// holds only the badge: the elapsed-time text beside it ticks every second and must not announce.
import { Badge } from "@lifefs/ui";
import type { ComponentProps } from "react";

export function LiveBadge(props: ComponentProps<typeof Badge>) {
  return (
    <span role="status" aria-live="polite">
      <Badge {...props} />
    </span>
  );
}

// The report button text changes in place, so a hidden region speaks the result.
export function ReportAnnouncement({ isCopied }: { readonly isCopied: boolean }) {
  return (
    <span role="status" aria-live="polite" className="sr-only">
      {isCopied ? "Report copied" : ""}
    </span>
  );
}
