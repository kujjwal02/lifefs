import {
  DropdownMenu as MenuPrimitive,
  Popover as PopoverPrimitive,
  Tooltip as TooltipPrimitive,
} from "radix-ui";
import type { ReactElement, ReactNode } from "react";
import { cn } from "./cn";
import { focusOnPress } from "./focus-history";
import { popupClass, popupRowClass, tooltipClass } from "./surfaces";

type Side = "top" | "right" | "bottom" | "left";

export interface TooltipProps {
  readonly content: ReactNode;
  readonly side?: Side;
  /** One focusable element. The tooltip adds to its name; it never replaces a label. */
  readonly children: ReactElement;
}

/** A short hint on hover and keyboard focus. Needs `UiProvider` above it. */
export function Tooltip({ content, side = "bottom", children }: TooltipProps) {
  return (
    <TooltipPrimitive.Root>
      <TooltipPrimitive.Trigger asChild>{children}</TooltipPrimitive.Trigger>
      <TooltipPrimitive.Portal>
        <TooltipPrimitive.Content
          data-ui="popup"
          side={side}
          sideOffset={6}
          className={tooltipClass}
        >
          {content}
        </TooltipPrimitive.Content>
      </TooltipPrimitive.Portal>
    </TooltipPrimitive.Root>
  );
}

export interface PopoverProps {
  /** One focusable element that opens the popover. */
  readonly trigger: ReactElement;
  readonly children: ReactNode;
  readonly align?: "start" | "center" | "end";
  readonly side?: Side;
  readonly className?: string;
}

/** A frosted panel anchored to its trigger, for small forms and detail. */
export function Popover({
  trigger,
  children,
  align = "start",
  side = "bottom",
  className,
}: PopoverProps) {
  return (
    <PopoverPrimitive.Root>
      <PopoverPrimitive.Trigger asChild>{trigger}</PopoverPrimitive.Trigger>
      <PopoverPrimitive.Portal>
        <PopoverPrimitive.Content
          data-ui="popup"
          align={align}
          side={side}
          sideOffset={6}
          className={cn(popupClass, "p-3 outline-none", className)}
        >
          {children}
        </PopoverPrimitive.Content>
      </PopoverPrimitive.Portal>
    </PopoverPrimitive.Root>
  );
}

/** One line in a Menu. A destructive action states its tone so it reads as one. */
export type MenuEntry =
  | {
      readonly kind: "action";
      readonly label: string;
      readonly onSelect: () => void;
      readonly icon?: ReactNode;
      readonly shortcut?: string;
      readonly tone?: "default" | "danger";
      readonly disabled?: boolean;
    }
  | { readonly kind: "heading"; readonly label: string }
  | { readonly kind: "separator" };

function MenuLine({ entry }: { entry: MenuEntry }) {
  switch (entry.kind) {
    case "separator":
      return <MenuPrimitive.Separator className="mx-1 my-1 h-px bg-line" />;
    case "heading":
      return (
        <MenuPrimitive.Label className="px-2 pt-1.5 pb-1 text-caption font-medium text-muted">
          {entry.label}
        </MenuPrimitive.Label>
      );
    case "action":
      return (
        <MenuPrimitive.Item
          disabled={entry.disabled ?? false}
          onSelect={entry.onSelect}
          className={cn(
            popupRowClass,
            "[&_svg]:text-muted",
            entry.tone === "danger" && "text-danger [&_svg]:text-danger",
          )}
        >
          {entry.icon}
          <span className="min-w-0 flex-1 truncate">{entry.label}</span>
          {entry.shortcut === undefined ? null : (
            <kbd className="text-caption text-muted">{entry.shortcut}</kbd>
          )}
        </MenuPrimitive.Item>
      );
  }
}

export interface MenuProps {
  /** One focusable element, usually an IconButton. */
  readonly trigger: ReactElement;
  readonly entries: readonly MenuEntry[];
  readonly align?: "start" | "center" | "end";
}

/** A dropdown of actions, built from a list so every caller gets the same rows. */
export function Menu({ trigger, entries, align = "end" }: MenuProps) {
  return (
    <MenuPrimitive.Root>
      <MenuPrimitive.Trigger asChild onPointerDown={focusOnPress}>
        {trigger}
      </MenuPrimitive.Trigger>
      <MenuPrimitive.Portal>
        <MenuPrimitive.Content
          data-ui="popup"
          align={align}
          sideOffset={6}
          className={cn(popupClass, "min-w-48 p-1")}
        >
          {entries.map((entry, index) => (
            // Entries have no id and never reorder while the menu is open.
            <MenuLine key={index} entry={entry} />
          ))}
        </MenuPrimitive.Content>
      </MenuPrimitive.Portal>
    </MenuPrimitive.Root>
  );
}
