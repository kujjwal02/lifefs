import type { ComponentProps, ReactNode } from "react";
import { cn } from "./cn";

const itemClass =
  "flex h-8 w-full items-center gap-2 rounded-sm px-2 text-left text-muted transition-colors duration-(--duration-press) hover:bg-tint-strong hover:text-ink [&_svg]:size-4 [&_svg]:shrink-0";
const chosenClass =
  "bg-accent-soft font-semibold text-accent hover:bg-accent-soft hover:text-accent";

export interface NavItemProps
  extends Omit<ComponentProps<"button">, "type" | "children" | "aria-current" | "aria-pressed"> {
  readonly icon: ReactNode;
  readonly label: string;
  /** A key hint on the right, such as a `Kbd`. */
  readonly trailing?: ReactNode;
  /**
   * `page`: the item names the screen on show. `pressed` and `unpressed`: the item toggles a
   * panel. `plain`: an action.
   */
  readonly state?: "page" | "other_page" | "pressed" | "unpressed" | "plain";
}

/** One sidebar item: a screen, a panel toggle or an action. */
export function NavItem({
  icon,
  label,
  trailing,
  state = "plain",
  className,
  ...props
}: NavItemProps) {
  const isChosen = state === "page" || state === "pressed";
  return (
    <button
      type="button"
      aria-current={state === "page" ? "page" : undefined}
      aria-pressed={state === "pressed" || state === "unpressed" ? state === "pressed" : undefined}
      className={cn(itemClass, isChosen && chosenClass, className)}
      {...props}
    >
      {icon}
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {trailing}
    </button>
  );
}

export interface ListboxOptionProps {
  /** The id `aria-activedescendant` points at while this option is picked. */
  readonly id: string;
  readonly isPicked: boolean;
  readonly onChoose: () => void;
  readonly children: ReactNode;
}

/**
 * One option of a listbox whose text field keeps focus (the combobox pattern): the field moves
 * the pick, so an option is never a tab stop. A pointer press chooses it.
 */
export function ListboxOption({ id, isPicked, onChoose, children }: ListboxOptionProps) {
  return (
    <div
      id={id}
      role="option"
      tabIndex={-1}
      aria-selected={isPicked}
      onClick={onChoose}
      onKeyDown={(event) => {
        if (event.key === "Enter") onChoose();
      }}
      className={cn(
        "flex h-8 w-full cursor-default items-center gap-2 rounded-sm px-2 text-left text-ink transition-colors duration-(--duration-press) hover:bg-tint-strong",
        isPicked && "bg-accent-soft text-accent hover:bg-accent-soft",
      )}
    >
      {children}
    </div>
  );
}
