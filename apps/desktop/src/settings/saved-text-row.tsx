// A text setting that saves when the field loses focus or Enter is pressed.
import { Input } from "@lifefs/ui";
import { useId, useState } from "react";
import { failureMessage } from "../server/api";
import { useChangeSetting } from "../server/settings-queries";
import { SettingError, SettingRow } from "./rows";

/** The draft being edited and its save. The draft is null while the saved value shows. */
function useSavedText(field: "my_name" | "time_zone", savedValue: string | null) {
  const change = useChangeSetting();
  const [draft, setDraft] = useState<string | null>(null);
  const shown = draft ?? savedValue ?? "";
  const commit = () => {
    if (draft === null) return;
    const trimmed = draft.trim();
    if (trimmed === (savedValue ?? "")) {
      setDraft(null);
      return;
    }
    change.mutate(
      { field, value: trimmed === "" ? null : trimmed },
      {
        onSuccess: () => {
          setDraft(null);
        },
      },
    );
  };
  return { change, shown, edit: setDraft, commit };
}

export function SavedTextRow({
  field,
  title,
  subtitle,
  savedValue,
  placeholder,
  suggestions,
}: {
  readonly field: "my_name" | "time_zone";
  readonly title: string;
  readonly subtitle: string;
  /** What the server holds. Null: nothing is set. */
  readonly savedValue: string | null;
  readonly placeholder: string;
  /** Values the browser offers as the user types, so a long list is searchable. */
  readonly suggestions?: readonly string[];
}) {
  const { change, shown, edit, commit } = useSavedText(field, savedValue);
  const listId = useId();
  return (
    <SettingRow
      title={title}
      subtitle={subtitle}
      control={
        <Input
          aria-label={title}
          className="w-56"
          value={shown}
          placeholder={placeholder}
          list={suggestions === undefined ? undefined : listId}
          autoComplete="off"
          spellCheck={false}
          aria-busy={change.isPending || undefined}
          onChange={(event) => {
            edit(event.target.value);
          }}
          onBlur={commit}
          onKeyDown={(event) => {
            if (event.key === "Enter") event.currentTarget.blur();
          }}
        />
      }
      detail={
        <>
          {suggestions === undefined ? null : (
            <datalist id={listId}>
              {suggestions.map((suggestion) => (
                <option key={suggestion} value={suggestion} />
              ))}
            </datalist>
          )}
          <SettingError message={change.isError ? failureMessage(change.error) : null} />
        </>
      }
    />
  );
}
