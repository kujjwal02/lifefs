import { IconX } from "@tabler/icons-react";
import { AlertDialog as AlertPrimitive, Dialog as DialogPrimitive } from "radix-ui";
import type { ReactNode } from "react";
import { Button, IconButton } from "./button";
import { cn } from "./cn";
import { lastFocusedOnPage } from "./focus-history";

const scrimClass = "fixed inset-0 z-50 bg-(--scrim)";
const sheetClass =
  "fixed top-1/2 left-1/2 z-55 flex max-h-[calc(100dvh-48px)] w-[min(480px,calc(100vw-32px))] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden rounded-xl border border-line bg-surface text-ink shadow-float outline-none";
const titleClass = "text-title font-semibold tracking-[-0.01em]";
const descriptionClass = "mt-1.5 text-body text-muted";

/**
 * Radix returns focus to a `Dialog.Trigger` on close. These dialogs open from state and have no
 * trigger, so Radix sent focus to the page. They return it to the newest focused element still
 * on the page, then call `onClosed`, so an action that moves focus runs last.
 */
function returnFocus(onClosed: (() => void) | undefined) {
  return {
    onCloseAutoFocus: (event: Event) => {
      event.preventDefault();
      const closing = event.currentTarget instanceof Element ? event.currentTarget : null;
      lastFocusedOnPage(closing)?.focus();
      onClosed?.();
    },
  };
}

export interface DialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly title: ReactNode;
  readonly description?: ReactNode;
  readonly children?: ReactNode;
  /** The actions, right-aligned. Put the primary action last. */
  readonly footer?: ReactNode;
  readonly className?: string;
  /** Runs once the dialog has closed and returned focus, for an action that moves focus. */
  readonly onClosed?: () => void;
}

/** A focused task that must finish or be dismissed before the user goes on. */
export function Dialog({
  open,
  onOpenChange,
  title,
  description,
  children,
  footer,
  className,
  onClosed,
}: DialogProps) {
  return (
    <DialogPrimitive.Root open={open} onOpenChange={onOpenChange}>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Overlay data-ui="scrim" className={scrimClass} />
        <DialogPrimitive.Content
          data-ui="sheet"
          className={cn(sheetClass, className)}
          {...returnFocus(onClosed)}
          {...(description === undefined ? { "aria-describedby": undefined } : {})}
        >
          <div className="flex items-start gap-4 pt-5 pr-12 pl-5">
            <div className="min-w-0 flex-1">
              <DialogPrimitive.Title className={titleClass}>{title}</DialogPrimitive.Title>
              {description === undefined ? null : (
                <DialogPrimitive.Description className={descriptionClass}>
                  {description}
                </DialogPrimitive.Description>
              )}
            </div>
          </div>
          {children === undefined ? null : (
            <div className="min-h-0 overflow-auto px-5 pt-4">{children}</div>
          )}
          {footer === undefined ? (
            <div className="pb-5" />
          ) : (
            <div className="flex justify-end gap-2 px-5 pt-5 pb-4">{footer}</div>
          )}
          {/* Last in tab order, so opening the dialog focuses its first field, not Close. */}
          <DialogPrimitive.Close asChild>
            <IconButton
              label="Close"
              icon={<IconX aria-hidden />}
              size="sm"
              className="absolute top-4 right-4"
            />
          </DialogPrimitive.Close>
        </DialogPrimitive.Content>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}

export interface ConfirmProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly title: ReactNode;
  /** What will happen and what cannot be undone. */
  readonly description: ReactNode;
  /** The verb on the confirm button, such as "Delete meeting". */
  readonly action: string;
  readonly onConfirm: () => void;
  readonly tone: "default" | "danger";
}

/** Asks before an action that cannot be undone. Cancel has focus, so Enter is the safe choice. */
export function Confirm({
  open,
  onOpenChange,
  title,
  description,
  action,
  onConfirm,
  tone,
}: ConfirmProps) {
  return (
    <AlertPrimitive.Root open={open} onOpenChange={onOpenChange}>
      <AlertPrimitive.Portal>
        <AlertPrimitive.Overlay data-ui="scrim" className={scrimClass} />
        <AlertPrimitive.Content
          data-ui="sheet"
          className={cn(sheetClass, "w-[min(400px,calc(100vw-32px))]")}
          {...returnFocus(undefined)}
        >
          <div className="px-5 pt-5">
            <AlertPrimitive.Title className={titleClass}>{title}</AlertPrimitive.Title>
            <AlertPrimitive.Description className={descriptionClass}>
              {description}
            </AlertPrimitive.Description>
          </div>
          <div className="flex justify-end gap-2 px-5 pt-5 pb-4">
            <AlertPrimitive.Cancel asChild>
              <Button variant="secondary">Cancel</Button>
            </AlertPrimitive.Cancel>
            <AlertPrimitive.Action asChild>
              <Button variant={tone === "danger" ? "danger" : "primary"} onClick={onConfirm}>
                {action}
              </Button>
            </AlertPrimitive.Action>
          </div>
        </AlertPrimitive.Content>
      </AlertPrimitive.Portal>
    </AlertPrimitive.Root>
  );
}
