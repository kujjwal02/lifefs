import { IconCheck, IconSelector } from "@tabler/icons-react";
import { Select as SelectPrimitive } from "radix-ui";
import type { ReactNode } from "react";
import { cn } from "./cn";
import type { FieldControlProps } from "./fields";
import { fieldClass, popupClass, popupRowClass } from "./surfaces";

export interface SelectOption<T extends string> {
  readonly value: T;
  readonly label: ReactNode;
  /** A second line that explains the choice. */
  readonly hint?: string;
}

export interface SelectProps<T extends string> {
  readonly value: T | undefined;
  readonly options: readonly SelectOption<T>[];
  readonly onValueChange: (value: T) => void;
  readonly placeholder?: string;
  readonly disabled?: boolean;
  /** Pass the props from Field, or an `aria-label` when the select stands alone. */
  readonly control?: FieldControlProps;
  readonly "aria-label"?: string;
  readonly className?: string;
}

function SelectList<T extends string>({ options }: { options: readonly SelectOption<T>[] }) {
  return (
    <SelectPrimitive.Portal>
      <SelectPrimitive.Content
        data-ui="popup"
        position="popper"
        sideOffset={4}
        className={cn(
          popupClass,
          "max-h-(--radix-select-content-available-height) min-w-(--radix-select-trigger-width) overflow-hidden",
        )}
      >
        <SelectPrimitive.Viewport className="p-1">
          {options.map((option) => (
            <SelectPrimitive.Item
              key={option.value}
              value={option.value}
              className={cn(popupRowClass, "py-1 pr-7")}
            >
              <span className="min-w-0">
                <SelectPrimitive.ItemText>{option.label}</SelectPrimitive.ItemText>
                {option.hint === undefined ? null : (
                  <span className="block text-caption text-muted">{option.hint}</span>
                )}
              </span>
              <SelectPrimitive.ItemIndicator className="absolute right-2 text-accent">
                <IconCheck size={14} stroke={2.5} aria-hidden />
              </SelectPrimitive.ItemIndicator>
            </SelectPrimitive.Item>
          ))}
        </SelectPrimitive.Viewport>
      </SelectPrimitive.Content>
    </SelectPrimitive.Portal>
  );
}

/** A list of choices over a closed union. The value can only be one of the options. */
export function Select<T extends string>({
  value,
  options,
  onValueChange,
  placeholder,
  disabled,
  control,
  className,
  ...aria
}: SelectProps<T>) {
  return (
    <SelectPrimitive.Root
      // An empty string shows the placeholder and keeps the select controlled.
      value={value ?? ""}
      disabled={disabled ?? false}
      onValueChange={(next) => {
        const chosen = options.find((option) => option.value === next);
        if (chosen !== undefined) onValueChange(chosen.value);
      }}
    >
      <SelectPrimitive.Trigger
        {...control}
        {...aria}
        className={cn(
          fieldClass,
          "flex h-8 items-center justify-between gap-2 px-2.5 text-left data-placeholder:text-muted",
          className,
        )}
      >
        <span className="min-w-0 truncate">
          <SelectPrimitive.Value placeholder={placeholder} />
        </span>
        <SelectPrimitive.Icon className="text-muted">
          <IconSelector size={14} aria-hidden />
        </SelectPrimitive.Icon>
      </SelectPrimitive.Trigger>
      <SelectList options={options} />
    </SelectPrimitive.Root>
  );
}
