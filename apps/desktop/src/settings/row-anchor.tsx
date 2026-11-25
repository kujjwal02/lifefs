// Settings opened at a row: the tray, a notification or a Setup step names the row that holds the
// fix, and the row scrolls into view and flashes once. A row renders after its pane's reads land,
// so the row itself scrolls when it mounts; the pane never waits for it.
import { createContext, type ReactNode, useContext, useEffect, useRef } from "react";
import { commands, type SettingsRow } from "../gen/bindings";

/** A request to show a row. `seq` tells two requests for the same row apart. */
export interface RowRequest {
  readonly row: SettingsRow;
  readonly seq: number;
}

const RequestedRowContext = createContext<RowRequest | null>(null);

/** The row the window was last asked to show, for the anchors below it. */
export const RequestedRowProvider = RequestedRowContext.Provider;

/**
 * Shows Settings at a row. The app knows which pane holds each row, so it switches the pane and
 * this window hears the same event the tray sends.
 */
export function showSettingsRow(row: SettingsRow): void {
  void commands.openSettingsRow(row);
}

function prefersReducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** Wraps a row that the app links to. It scrolls into view and flashes when asked for. */
export function RowAnchor({
  row,
  children,
}: {
  readonly row: SettingsRow;
  readonly children: ReactNode;
}) {
  const requested = useContext(RequestedRowContext);
  const element = useRef<HTMLDivElement>(null);
  const seq = requested?.row === row ? requested.seq : null;
  useEffect(() => {
    if (seq === null) return;
    element.current?.scrollIntoView({
      block: "center",
      behavior: prefersReducedMotion() ? "auto" : "smooth",
    });
  }, [seq]);
  return (
    <div ref={element} id={`row-${row}`} className="relative">
      {children}
      {seq === null ? null : (
        // Keyed by the request, so a second request for the same row flashes again. It sits
        // above the row, so an opaque row background cannot hide it, and lets clicks through.
        <span
          key={seq}
          aria-hidden
          className="pointer-events-none absolute inset-0 animate-[fade-out_var(--duration-reveal)_var(--ease-out)_800ms_both] bg-accent/15"
        />
      )}
    </div>
  );
}
