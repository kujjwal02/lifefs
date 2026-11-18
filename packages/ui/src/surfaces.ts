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
  "w-full min-w-0 rounded-md border border-control/70 bg-surface text-body text-ink transition-[border-color] duration-(--duration-press) ease-out placeholder:text-muted hover:border-control focus-visible:border-focus focus-visible:outline-1 focus-visible:outline-offset-0 aria-invalid:border-danger disabled:opacity-55";
