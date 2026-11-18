import type { ReactNode } from "react";
import { cn } from "./cn";

export interface PageProps {
  readonly title: ReactNode;
  /** One line under the title. */
  readonly description?: ReactNode;
  /** Small context next to the title, such as a count or a date. */
  readonly aside?: ReactNode;
  /** Buttons on the right of the title row. */
  readonly actions?: ReactNode;
  /** "reading" caps the line length for settings and notes; "full" is for tables and timelines. */
  readonly width?: "reading" | "full";
  readonly children: ReactNode;
  readonly className?: string;
}

/** One screen: a heading row and its content, padded and scrollable. */
export function Page({
  title,
  description,
  aside,
  actions,
  width = "reading",
  children,
  className,
}: PageProps) {
  return (
    <div className={cn("h-full overflow-y-auto px-8 pt-8 pb-16", className)}>
      <div
        className={cn(
          "mx-auto flex flex-col gap-8",
          width === "reading" ? "max-w-3xl" : "max-w-none",
        )}
      >
        <header className="flex items-start justify-between gap-6">
          <div className="flex min-w-0 flex-col gap-1">
            <div className="flex items-baseline gap-3">
              <h1 className="text-heading tracking-[-0.015em]">{title}</h1>
              {aside === undefined ? null : <span className="text-body text-muted">{aside}</span>}
            </div>
            {description === undefined ? null : (
              <p className="max-w-[65ch] text-body text-muted">{description}</p>
            )}
          </div>
          {actions === undefined ? null : (
            <div className="flex shrink-0 items-center gap-2">{actions}</div>
          )}
        </header>
        {children}
      </div>
    </div>
  );
}

export interface SectionProps {
  readonly title: ReactNode;
  readonly aside?: ReactNode;
  /** One control on the right of the section heading. */
  readonly action?: ReactNode;
  readonly children: ReactNode;
  readonly className?: string;
}

/** A titled group inside a Page. */
export function Section({ title, aside, action, children, className }: SectionProps) {
  return (
    <section className={cn("flex flex-col gap-3", className)}>
      <div className="flex min-h-7 items-center gap-2 border-b border-line pb-2">
        <h2 className="text-title">{title}</h2>
        {aside === undefined ? null : <span className="text-caption text-muted">{aside}</span>}
        {action === undefined ? null : <span className="ml-auto">{action}</span>}
      </div>
      {children}
    </section>
  );
}
