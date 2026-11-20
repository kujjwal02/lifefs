import { cva, type VariantProps } from "class-variance-authority";
import { Tooltip as TooltipPrimitive } from "radix-ui";
import type { ComponentProps, MouseEvent, ReactNode } from "react";
import { cn } from "./cn";
import { tooltipClass } from "./surfaces";

const buttonVariants = cva(
  [
    "inline-flex shrink-0 items-center justify-center gap-1.5 rounded-md font-medium whitespace-nowrap select-none",
    "transition-[background-color,border-color,color,transform] duration-(--duration-press) ease-out",
    "active:scale-[0.97] motion-reduce:active:scale-100",
    "disabled:pointer-events-none disabled:opacity-50 aria-disabled:pointer-events-none aria-disabled:opacity-50",
    "[&_svg]:pointer-events-none [&_svg]:shrink-0",
  ],
  {
    variants: {
      variant: {
        primary: "bg-accent text-on-accent hover:bg-accent/90",
        secondary: "border border-line bg-surface text-ink shadow-control hover:bg-subtle",
        ghost: "text-ink hover:bg-tint-strong",
        /** A ghost with a resting tint, for actions that sit on the page with no frame. */
        tinted: "bg-tint text-ink hover:bg-tint-strong",
        quiet: "text-muted hover:bg-tint-strong hover:text-ink",
        danger: "bg-danger text-on-danger hover:bg-danger/90",
      },
      size: {
        sm: "h-7 px-2.5 text-caption [&_svg]:size-3.5",
        md: "h-8 px-3 text-body [&_svg]:size-4",
        lg: "h-10 px-4 text-title [&_svg]:size-4.5",
      },
    },
    defaultVariants: { variant: "secondary", size: "md" },
  },
);

type ButtonVariants = VariantProps<typeof buttonVariants>;
export type ButtonVariant = NonNullable<ButtonVariants["variant"]>;
export type ButtonSize = NonNullable<ButtonVariants["size"]>;

export interface ButtonProps extends Omit<ComponentProps<"button">, "type"> {
  readonly variant?: ButtonVariant;
  readonly size?: ButtonSize;
  /** "submit" only inside a form. Everything else is a plain button. */
  readonly type?: "button" | "submit";
  /**
   * The button's action is running. Clicks and form submits do nothing until it ends. Unlike
   * `disabled`, the button keeps focus, so a keyboard user stays where they acted, and hears
   * that it is busy.
   */
  readonly isPending?: boolean;
}

/** A labelled action. Icons go inside as children, before or after the text. */
export function Button({
  variant,
  size,
  type = "button",
  isPending = false,
  className,
  onClick,
  ...props
}: ButtonProps) {
  const classes = cn(buttonVariants({ variant, size }), className);
  return (
    <button
      type={type}
      className={classes}
      {...props}
      aria-disabled={isPending || props["aria-disabled"]}
      aria-busy={isPending || props["aria-busy"]}
      onClick={(event: MouseEvent<HTMLButtonElement>) => {
        // A pending submit button must not submit its form again.
        if (isPending) {
          event.preventDefault();
          return;
        }
        onClick?.(event);
      }}
    />
  );
}

const iconSizes = { sm: "size-7 [&_svg]:size-3.5", md: "size-8 [&_svg]:size-4" } as const;

export interface IconButtonProps extends Omit<ButtonProps, "children" | "size"> {
  /** The accessible name. It also shows as the tooltip, so the action is never a guess. */
  readonly label: string;
  readonly icon: ReactNode;
  readonly size?: keyof typeof iconSizes;
  /** A shortcut hint shown in the tooltip, such as "⌘K". */
  readonly shortcut?: string;
}

/** An icon-only button. It always has a name and a tooltip. */
export function IconButton({
  label,
  icon,
  size = "md",
  shortcut,
  variant = "quiet",
  className,
  ...props
}: IconButtonProps) {
  return (
    <TooltipPrimitive.Root>
      <TooltipPrimitive.Trigger asChild>
        <Button
          aria-label={label}
          variant={variant}
          className={cn("px-0", iconSizes[size], className)}
          {...props}
        >
          {icon}
        </Button>
      </TooltipPrimitive.Trigger>
      <TooltipPrimitive.Portal>
        <TooltipPrimitive.Content
          data-ui="popup"
          side="bottom"
          sideOffset={6}
          className={tooltipClass}
        >
          {label}
          {shortcut === undefined ? null : <kbd className="ml-2 text-muted">{shortcut}</kbd>}
        </TooltipPrimitive.Content>
      </TooltipPrimitive.Portal>
    </TooltipPrimitive.Root>
  );
}
