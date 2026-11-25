import { Tabs as TabsPrimitive } from "radix-ui";
import type { ReactNode, Ref } from "react";
import { cn } from "./cn";
import { segmentClass, segmentTrackClass } from "./surfaces";
import type { Choice } from "./toggles";

interface TabsProps<T extends string> {
  /** Names the tab list for screen readers. */
  readonly label: string;
  readonly value: T;
  readonly options: readonly Choice<T>[];
  readonly onValueChange: (value: T) => void;
  /** One pane per option, so a missing or misspelt pane fails to compile. */
  readonly panels: Readonly<Record<T, ReactNode>>;
  /** The scroll box of a pane whose content scrolls it, such as a list that follows playback. */
  readonly panelRefs?: Readonly<Partial<Record<T, Ref<HTMLDivElement>>>>;
  /** Classes for every panel. A panel is absolute; an `inset-x` class moves its sides. */
  readonly panelClassName?: string;
  readonly className?: string;
}

/**
 * Panes over a closed union: a segmented tab list, and under it one panel per option, which
 * fills the rest of the height and scrolls on its own. Each panel is linked to its tab, so a
 * screen reader names the pane it is in.
 *
 * Every panel stays mounted. A hidden one is invisible but keeps its box: `display: none` would
 * drop the box, and WebKit then loses the scroll position. So a draft and a scroll position
 * survive a tab switch.
 */
export function Tabs<T extends string>({
  label,
  value,
  options,
  onValueChange,
  panels,
  panelRefs,
  panelClassName,
  className,
}: TabsProps<T>) {
  return (
    <TabsPrimitive.Root
      value={value}
      onValueChange={(next) => {
        const chosen = options.find((option) => option.value === next);
        if (chosen !== undefined) onValueChange(chosen.value);
      }}
      className={cn("flex min-h-0 flex-col gap-3", className)}
    >
      <TabsPrimitive.List aria-label={label} className={segmentTrackClass}>
        {options.map((option) => (
          <TabsPrimitive.Trigger key={option.value} value={option.value} className={segmentClass}>
            {option.label}
          </TabsPrimitive.Trigger>
        ))}
      </TabsPrimitive.List>
      <div className="relative min-h-0 flex-1">
        {options.map((option) => (
          <TabsPrimitive.Content
            key={option.value}
            ref={panelRefs?.[option.value]}
            value={option.value}
            forceMount
            // The panel is a tab stop, and a scrolling parent clips an outline drawn outside it.
            className={cn(
              "absolute inset-x-0 inset-y-0 overflow-y-auto focus-visible:-outline-offset-2 data-[state=inactive]:invisible",
              panelClassName,
            )}
          >
            {panels[option.value]}
          </TabsPrimitive.Content>
        ))}
      </div>
    </TabsPrimitive.Root>
  );
}
