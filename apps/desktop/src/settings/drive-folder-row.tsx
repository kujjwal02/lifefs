// The folder in My Drive that new call recordings go to. The server checks the name and says
// why it refuses one, so the field shows the server's words.
import { Input, Skeleton } from "@lifefs/ui";
import { useState } from "react";
import { failureMessage } from "../server/api";
import { useChangeSetting, useOwnerSettings } from "../server/settings-queries";
import { SettingError, SettingRow } from "./rows";

const title = "Folder in My Drive";
const subtitle =
  "New recordings go to this folder. Recordings copied before stay in the folder they went to.";

function DriveFolderField({ savedFolder }: { readonly savedFolder: string }) {
  const change = useChangeSetting();
  // Null while the saved name shows.
  const [draft, setDraft] = useState<string | null>(null);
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
          setDraft(null);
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
          className="w-56"
          value={draft ?? savedFolder}
          autoComplete="off"
          spellCheck={false}
          aria-busy={change.isPending || undefined}
          onChange={(event) => {
            setDraft(event.target.value);
          }}
          onBlur={commit}
          onKeyDown={(event) => {
            if (event.key === "Enter") event.currentTarget.blur();
          }}
        />
      }
      detail={<SettingError message={change.isError ? failureMessage(change.error) : null} />}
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
  if (owner.data === undefined) return <Skeleton className="m-3 h-10 rounded-md" />;
  return <DriveFolderField savedFolder={owner.data.drive_root_folder} />;
}
