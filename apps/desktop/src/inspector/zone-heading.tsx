// The inspector states its zone once, in the sidebar and in the jobs table header, and its dense
// rows show bare times. The stated label is the zone's offset today; a row on the other side of a
// clock change carries its own label, so no row borrows one that is wrong for it.
import { createContext, type ReactNode, useContext } from "react";
import { useDayClockMs } from "../clock";
import { useShownTimes } from "../shell/shown-zone";

const ZoneHeadingContext = createContext<string | null>(null);

export function ZoneHeadingProvider({ children }: { readonly children: ReactNode }) {
  const times = useShownTimes();
  const todayMs = useDayClockMs();
  return <ZoneHeadingContext value={times.zoneLabel(todayMs)}>{children}</ZoneHeadingContext>;
}

/** "UTC+05:30", the label the inspector states once. */
export function useZoneHeading(): string {
  const label = useContext(ZoneHeadingContext);
  if (label === null)
    throw new Error("ZoneHeadingContext: wrap the inspector in ZoneHeadingProvider");
  return label;
}
