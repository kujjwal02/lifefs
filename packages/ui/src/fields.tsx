import { type ComponentProps, type ReactNode, useId } from "react";
import { cn } from "./cn";
import { fieldClass } from "./surfaces";

/** Props a field hands to its control so the label, hint and error are announced. */
export interface FieldControlProps {
  readonly id: string;
  readonly "aria-describedby": string | undefined;
  readonly "aria-invalid": boolean;
}

export interface FieldProps {
  readonly label: ReactNode;
  /** One short sentence on what the value does. An error replaces it. */
  readonly hint?: ReactNode;
  /** What is wrong and how to fix it. */
  readonly error?: string;
  /** Spread the props onto the control: `{(control) => <Input {...control} />}`. */
  readonly children: (control: FieldControlProps) => ReactNode;
  readonly className?: string;
}

/** A label, its control and a hint or error, wired for screen readers. */
export function Field({ label, hint, error, children, className }: FieldProps) {
  const id = useId();
  const noteId = `${id}-note`;
  const hasNote = error !== undefined || hint !== undefined;
  return (
    <div className={cn("flex flex-col gap-1.5", className)}>
      <label htmlFor={id} className="text-body font-medium text-ink">
        {label}
      </label>
      {children({
        id,
        "aria-describedby": hasNote ? noteId : undefined,
        "aria-invalid": error !== undefined,
      })}
      {error === undefined ? (
        hint === undefined ? null : (
          <p id={noteId} className="text-caption text-muted">
            {hint}
          </p>
        )
      ) : (
        <p id={noteId} role="alert" className="text-caption text-danger">
          {error}
        </p>
      )}
    </div>
  );
}

/** A single-line text input. Use inside Field, or give it an aria-label. */
export function Input({ className, ...props }: ComponentProps<"input">) {
  return <input className={cn(fieldClass, "h-8 px-2.5", className)} {...props} />;
}

/** A multi-line text input. Use inside Field, or give it an aria-label. */
export function Textarea({ className, ...props }: ComponentProps<"textarea">) {
  return (
    <textarea
      className={cn(fieldClass, "min-h-24 resize-y px-2.5 py-2 leading-relaxed", className)}
      {...props}
    />
  );
}
