// The folder in My Drive that new call recordings go to. The server checks the name and says
// why it refuses one, so the field shows the server's words.
import { Input, Skeleton } from "@lifefs/ui";
import { useEffect, useId, useState } from "react";
import { failureMessage } from "../server/api";
import { useChangeSetting, useOwnerSettings } from "../server/settings-queries";
import { SettingError, SettingRow } from "./rows";

const title = "Folder in My Drive";
const subtitle =
  "New recordings go to this folder. Recordings copied before stay in the folder they went to.";

/** How long the "Saved" line stays after a save lands. */
const SAVED_SHOWN_MS = 2000;

// Shrinks in a narrow Settings window so the title keeps room, and caps at the old width.
const fieldWidth = "w-[clamp(8rem,30vw,14rem)]";

/** Clears the save, and with it the "Saved" line, `SAVED_SHOWN_MS` after the save lands. */
function useSavedLineEnds(isSaved: boolean, resetChange: () => void) {
  useEffect(() => {
    if (!isSaved) return;
    const timer = setTimeout(resetChange, SAVED_SHOWN_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [isSaved, resetChange]);
}

function DriveFolderDetail({
  errorId,
  problem,
  isSaved,
}: {
  /** The id the field's `aria-describedby` names. */
  readonly errorId: string;
  readonly problem: string | null;
  readonly isSaved: boolean;
}) {
  return (
    <>
      <SettingError id={errorId} message={problem} />
      {/* The live region stays in the tree so its text is announced; while empty, sr-only
          takes it out of the row's flow so it adds no gap. */}
      <p role="status" className={isSaved ? "text-caption text-muted" : "sr-only"}>
        {isSaved ? "Saved. New recordings go to this folder." : ""}
      </p>
    </>
  );
}

function DriveFolderField({ savedFolder }: { readonly savedFolder: string }) {
  const change = useChangeSetting();
  const errorId = useId();
  // Null while the saved name shows.
  const [draft, setDraft] = useState<string | null>(null);
  const isSaved = change.isSuccess;
  useSavedLineEnds(isSaved, change.reset);
  const commit = () => {
    if (draft === null) return;
    const folder = draft.trim();
    if (folder === savedFolder) {
      setDraft(null);
      return;
    }
    change.mutate(
      { field: "drive_root_folder", value: folder },
      {
        onSuccess: () => {
          // A second edit typed while this save ran stays in the field.
          setDraft((current) => (current !== null && current.trim() === folder ? null : current));
        },
      },
    );
  };
  return (
    <SettingRow
      title={title}
      subtitle={subtitle}
      control={
        <Input
          aria-label={title}
          className={fieldWidth}
          value={draft ?? savedFolder}
          autoComplete="off"
          spellCheck={false}
          aria-busy={change.isPending || undefined}
          aria-invalid={change.isError}
          aria-describedby={change.isError ? errorId : undefined}
          onChange={(event) => {
            setDraft(event.target.value);
          }}
          onBlur={commit}
          onKeyDown={(event) => {
            if (event.key === "Enter") event.currentTarget.blur();
            // The folder decides where new recordings go, so a stray edit must be easy to drop.
            if (event.key === "Escape") setDraft(null);
          }}
        />
      }
      detail={
        <DriveFolderDetail
          errorId={errorId}
          problem={change.isError ? failureMessage(change.error) : null}
          isSaved={isSaved}
        />
      }
    />
  );
}

export function DriveFolderRow() {
  const owner = useOwnerSettings();
  if (owner.isError) {
    return (
      <SettingRow
        title={title}
        subtitle={subtitle}
        detail={<SettingError message={failureMessage(owner.error)} />}
      />
    );
  }
  if (owner.data === undefined) {
    return (
      <SettingRow
        title={title}
        subtitle={subtitle}
        control={<Skeleton className={`h-8 rounded-md ${fieldWidth}`} />}
      />
    );
  }
  return <DriveFolderField savedFolder={owner.data.drive_root_folder} />;
}
