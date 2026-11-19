import {
  IconAlertOctagon,
  IconAlertTriangle,
  IconCircleCheck,
  IconInfoCircle,
  IconLoader2,
  IconPointFilled,
} from "@tabler/icons-react";
import type { ComponentProps, ReactNode } from "react";
import { cn } from "./cn";

/** The state a badge reports. Each tone has its own glyph, so colour is never the only cue. */
export type BadgeTone =
  | "neutral"
  | "info"
  | "success"
  | "working"
  | "warning"
  | "danger"
  | "recording";

const glyphProps = { size: 12, stroke: 2.25, "aria-hidden": true } as const;

function toneStyle(tone: BadgeTone): { readonly className: string; readonly glyph: ReactNode } {
  switch (tone) {
    case "neutral":
      return { className: "bg-tint-strong text-muted-strong", glyph: null };
    case "info":
      return { className: "bg-accent-soft text-accent", glyph: <IconInfoCircle {...glyphProps} /> };
    case "success":
      return {
        className: "bg-success-soft text-success",
        glyph: <IconCircleCheck {...glyphProps} />,
      };
    case "working":
      return {
        className: "bg-tint-strong text-ink",
        glyph: <IconLoader2 {...glyphProps} className="animate-spin motion-reduce:animate-none" />,
      };
    case "warning":
      return {
        className: "bg-warning-soft text-warning",
        glyph: <IconAlertTriangle {...glyphProps} />,
      };
    case "danger":
      return {
        className: "bg-danger-soft text-danger",
        glyph: <IconAlertOctagon {...glyphProps} />,
      };
    case "recording":
      return {
        className: "bg-rec-soft text-rec-ink",
        glyph: <IconPointFilled {...glyphProps} size={14} className="-mx-0.5 text-rec" />,
      };
  }
}

export interface BadgeProps {
  readonly tone: BadgeTone;
  /** The word for the state, such as "Recording" or "Degraded". Always visible. */
  readonly children: ReactNode;
  readonly className?: string;
}

/** A short state label: glyph, word and tone together. */
export function Badge({ tone, children, className }: BadgeProps) {
  const style = toneStyle(tone);
  return (
    <span
      className={cn(
        "inline-flex h-5.5 shrink-0 items-center gap-1 rounded-sm px-1.5 text-caption font-medium whitespace-nowrap",
        style.className,
        className,
      )}
    >
      {style.glyph}
      {children}
    </span>
  );
}

/** A keyboard key or chord, such as ⌘K. */
export function Kbd({ className, ...props }: ComponentProps<"kbd">) {
  return (
    <kbd
      className={cn(
        "inline-flex h-5 min-w-5 items-center justify-center rounded-[5px] border border-line px-1 text-[0.6875rem] leading-none text-muted",
        className,
      )}
      {...props}
    />
  );
}

/** A placeholder block shaped like the content that is loading. Size it with classes. */
export function Skeleton({ className }: { readonly className?: string }) {
  return (
    <span
      aria-hidden
      className={cn("block rounded-sm bg-tint-strong animate-skeleton", className)}
    />
  );
}
