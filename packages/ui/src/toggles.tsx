import { IconCheck } from "@tabler/icons-react";
import { Checkbox as CheckboxPrimitive, Switch as SwitchPrimitive, ToggleGroup } from "radix-ui";
import { type ReactNode, useId } from "react";
import { cn } from "./cn";

interface ToggleProps {
  readonly label: ReactNode;
  /** One sentence on what turning it on does, such as what data it shares. */
  readonly hint?: ReactNode;
  readonly checked: boolean;
  readonly onCheckedChange: (checked: boolean) => void;
  readonly disabled?: boolean;
  readonly className?: string;
}

interface SwitchProps extends ToggleProps {
  /**
   * The last change is still being applied. The switch ignores presses until it ends. Unlike
   * `disabled`, it keeps focus, so a keyboard user stays where they acted.
   */
  readonly isPending?: boolean;
}

function ToggleText({ id, label, hint }: { id: string; label: ReactNode; hint: ReactNode }) {
  return (
    <span className="flex min-w-0 flex-col gap-0.5">
      <label htmlFor={id} className="text-body font-medium text-ink">
        {label}
      </label>
      {hint === undefined ? null : (
        <span id={`${id}-hint`} className="text-caption text-muted">
          {hint}
        </span>
      )}
    </span>
  );
}

/** An on/off setting as one row: label and hint on the left, the switch on the right. */
export function Switch({
  label,
  hint,
  checked,
  onCheckedChange,
  disabled,
  isPending = false,
  className,
}: SwitchProps) {
  const id = useId();
  return (
    <div className={cn("flex items-start justify-between gap-6", className)}>
      <ToggleText id={id} label={label} hint={hint} />
      <SwitchPrimitive.Root
        id={id}
        checked={checked}
        onCheckedChange={(isOn) => {
          if (!isPending) onCheckedChange(isOn);
        }}
        disabled={disabled ?? false}
        aria-disabled={isPending || undefined}
        aria-busy={isPending || undefined}
        aria-describedby={hint === undefined ? undefined : `${id}-hint`}
        className="relative mt-0.5 inline-flex h-5 w-8.5 shrink-0 items-center rounded-full bg-control transition-colors duration-(--duration-change) ease-out data-[state=checked]:bg-accent disabled:opacity-50 aria-disabled:opacity-50"
      >
        <SwitchPrimitive.Thumb className="block size-4 translate-x-0.5 rounded-full bg-thumb shadow-control transition-transform duration-(--duration-change) ease-out data-[state=checked]:translate-x-4 motion-reduce:transition-none" />
      </SwitchPrimitive.Root>
    </div>
  );
}

/** A checkbox with its label. The whole row is the hit target. */
export function Checkbox({
  label,
  hint,
  checked,
  onCheckedChange,
  disabled,
  className,
}: ToggleProps) {
  const id = useId();
  return (
    <div className={cn("flex items-start gap-2.5", className)}>
      <CheckboxPrimitive.Root
        id={id}
        checked={checked}
        onCheckedChange={(next) => {
          onCheckedChange(next === true);
        }}
        disabled={disabled ?? false}
        aria-describedby={hint === undefined ? undefined : `${id}-hint`}
        className="mt-0.5 inline-flex size-4 shrink-0 items-center justify-center rounded-[4px] border border-control bg-surface text-on-accent transition-colors duration-(--duration-press) data-[state=checked]:border-accent data-[state=checked]:bg-accent disabled:opacity-50"
      >
        <CheckboxPrimitive.Indicator>
          <IconCheck size={12} stroke={3} aria-hidden />
        </CheckboxPrimitive.Indicator>
      </CheckboxPrimitive.Root>
      <ToggleText id={id} label={label} hint={hint} />
    </div>
  );
}

export interface Choice<T extends string> {
  readonly value: T;
  readonly label: ReactNode;
}

export interface SegmentedProps<T extends string> {
  /** Names the group for screen readers. */
  readonly label: string;
  readonly value: T;
  readonly options: readonly Choice<T>[];
  readonly onValueChange: (value: T) => void;
  readonly className?: string;
}

/** Two to five mutually exclusive choices over a closed union. */
export function Segmented<T extends string>({
  label,
  value,
  options,
  onValueChange,
  className,
}: SegmentedProps<T>) {
  return (
    <ToggleGroup.Root
      type="single"
      aria-label={label}
      value={value}
      onValueChange={(next) => {
        // Radix reports "" when the active item is pressed again; a segmented control keeps it.
        const chosen = options.find((option) => option.value === next);
        if (chosen !== undefined) onValueChange(chosen.value);
      }}
      className={cn(
        "inline-flex h-8 items-center gap-0.5 self-start rounded-md bg-tint-strong p-0.5",
        className,
      )}
    >
      {options.map((option) => (
        <ToggleGroup.Item
          key={option.value}
          value={option.value}
          className="inline-flex h-full min-w-14 items-center justify-center gap-1.5 rounded-sm px-2.5 text-caption font-medium text-muted transition-colors duration-(--duration-press) hover:text-ink data-[state=on]:bg-surface data-[state=on]:text-ink data-[state=on]:shadow-control [&_svg]:size-3.5"
        >
          {option.label}
        </ToggleGroup.Item>
      ))}
    </ToggleGroup.Root>
  );
}
