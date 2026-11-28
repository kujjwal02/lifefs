// The zone this window shows times in: the server's, as the desktop caches it (decision 127).
// Read at start and kept in step with `TimeZoneChanged`. UTC until the desktop first read the
// server's settings, and in a plain browser preview.
import { isKnownZone, UTC_ZONE } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { createContext, type ReactNode, useContext, useEffect, useMemo, useState } from "react";
import { commands, events, type ZoneName } from "../gen/bindings";
import { type ShownTimes, shownTimes } from "../shown-times";
import { reportFailure } from "./webview-failure";

const ShownTimesContext = createContext<ShownTimes | null>(null);

/** The window's one check of a zone name: the app's zone database and the webview's can differ,
 * and Intl refuses a zone it lacks. A refused zone shows UTC, which is true, and is logged. */
function checkedZone(name: ZoneName): string {
  if (isKnownZone(name)) return name;
  reportFailure("time_zone_unknown");
  return UTC_ZONE;
}

export function ShownZoneProvider({ children }: { readonly children: ReactNode }) {
  const [timeZone, setTimeZone] = useState(UTC_ZONE);
  useEffect(() => {
    if (!isTauri()) return undefined;
    // A change event is newer than the stored value, so the stored value never overwrites it.
    let hasChanged = false;
    const stop = events.timeZoneChanged.listen(({ payload }) => {
      hasChanged = true;
      setTimeZone(checkedZone(payload.time_zone));
    });
    // The stored value is read once the listener is in place, so a change sent between the two
    // reaches the window as an event.
    stop
      .then(() => commands.desktopPreferences())
      .then((preferences) => {
        if (!hasChanged) setTimeZone(checkedZone(preferences.time_zone));
      })
      .catch(() => {
        reportFailure("time_zone_unread");
      });
    return () => {
      void stop.then((unlisten) => {
        unlisten();
      });
    };
  }, []);
  const times = useMemo(() => shownTimes(timeZone), [timeZone]);
  return <ShownTimesContext value={times}>{children}</ShownTimesContext>;
}

/** The window's times, in the zone it shows. */
export function useShownTimes(): ShownTimes {
  const times = useContext(ShownTimesContext);
  if (times === null) throw new Error("ShownTimesContext: wrap the window in ShownZoneProvider");
  return times;
}
