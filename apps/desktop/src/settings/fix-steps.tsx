// The steps a `needs_you` row asks the user to take outside the app, each command with a Copy
// button, so nothing has to be typed by hand.
import { Button } from "@lifefs/ui";
import { IconCheck, IconCopy } from "@tabler/icons-react";
import { useMutation } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { failureMessage } from "../server/api";
import { SettingError } from "./rows";

/** `text` as one single-quoted shell word. */
export function shellWord(text: string): string {
  return `'${text.replaceAll("'", `'\\''`)}'`;
}

/** One step: what it does, and the command to run in Terminal when it has one. */
export interface FixStep {
  readonly text: ReactNode;
  readonly command?: string;
}

function CopyButton({ command, label }: { readonly command: string; readonly label: string }) {
  const copy = useMutation({ mutationFn: () => navigator.clipboard.writeText(command) });
  return (
    <div className="flex shrink-0 flex-col items-end gap-1">
      <Button
        size="sm"
        variant="tinted"
        aria-label={`Copy: ${label}`}
        isPending={copy.isPending}
        onClick={() => {
          copy.mutate();
        }}
      >
        {copy.isSuccess ? <IconCheck aria-hidden /> : <IconCopy aria-hidden />}
        {copy.isSuccess ? "Copied" : "Copy"}
      </Button>
      <SettingError message={copy.isError ? failureMessage(copy.error) : null} />
    </div>
  );
}

function CommandLine({ command, label }: { readonly command: string; readonly label: string }) {
  return (
    <div className="flex items-start gap-2 rounded-sm bg-subtle px-2 py-1.5">
      <code className="min-w-0 flex-1 font-mono text-caption break-all text-ink select-all">
        {command}
      </code>
      <CopyButton command={command} label={label} />
    </div>
  );
}

/** Numbered steps under a row. `label` names the fix for the Copy buttons' accessible names. */
export function FixSteps({
  label,
  steps,
}: {
  readonly label: string;
  readonly steps: readonly FixStep[];
}) {
  return (
    <ol
      aria-label={label}
      className="flex list-decimal flex-col gap-2 pl-5 text-caption text-muted"
    >
      {steps.map((step, index) => (
        <li key={String(index)} className="pl-1">
          <div className="flex flex-col gap-1.5 text-pretty">
            <span>{step.text}</span>
            {step.command === undefined ? null : (
              <CommandLine command={step.command} label={`${label}, step ${String(index + 1)}`} />
            )}
          </div>
        </li>
      ))}
    </ol>
  );
}
