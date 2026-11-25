// Class strings shared by several primitives. Internal: apps style through components.

/** Tooltip bubble. */
export const tooltipClass =
  "z-70 max-w-64 rounded-sm border border-line bg-surface px-2 py-1 text-caption text-ink shadow-pop";

/** Frosted floating panel for menus, select lists and popovers. */
export const popupClass =
  "z-60 rounded-lg border border-line bg-(--frost) text-ink shadow-pop backdrop-blur-[20px] backdrop-saturate-180";

/** A row inside a popup list. */
export const popupRowClass =
  "relative flex min-h-7 cursor-default items-center gap-2 rounded-sm px-2 text-body outline-none select-none data-highlighted:bg-tint-strong data-disabled:opacity-50 [&_svg]:size-4 [&_svg]:shrink-0";

/** Text inputs and the select trigger. */
export const fieldClass =
  "w-full min-w-0 rounded-md border border-control bg-surface text-body text-ink transition-[border-color] duration-(--duration-press) ease-out placeholder:text-muted hover:border-muted focus-visible:border-focus focus-visible:outline-1 focus-visible:outline-offset-0 aria-invalid:border-danger disabled:opacity-55";

/** The track of a segmented control or a tab list. */
export const segmentTrackClass =
  "inline-flex h-8 items-center gap-0.5 self-start rounded-md bg-tint-strong p-0.5";

/** One segment. Radix marks the chosen one `on` in a toggle group and `active` in tabs. */
export const segmentClass =
  "inline-flex h-full min-w-14 items-center justify-center gap-1.5 rounded-sm px-2.5 text-caption font-medium text-muted transition-colors duration-(--duration-press) hover:text-ink data-[state=active]:bg-surface data-[state=active]:text-ink data-[state=active]:shadow-control data-[state=on]:bg-surface data-[state=on]:text-ink data-[state=on]:shadow-control [&_svg]:size-3.5";
