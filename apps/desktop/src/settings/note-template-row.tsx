// The owner's note template (decision 116): one file at a fixed place that the server reads at
// each render. Open writes the built-in template there first; a broken file shows its error here.
import { Button, Skeleton } from "@lifefs/ui";
import { isTauri } from "@tauri-apps/api/core";
import { useMutation, useQuery } from "@tanstack/react-query";
import { shortPath } from "../format";
import { commands, type NoteTemplateUse } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { SettingError, SettingRow } from "./rows";

function templateReason(templateUse: NoteTemplateUse, path: string): string {
  switch (templateUse.kind) {
    case "built_in":
      return `Notes use the built-in layout. Open saves a copy to edit at ${shortPath(path)}.`;
    case "owner":
      return `Notes use your template at ${shortPath(path)}.`;
    case "broken":
      return "Your template has an error, so notes use the built-in layout.";
  }
}

const outsideApp =
  "The template file is on the Mac that runs the server. Open it in the lifefs app there.";
const otherMachine =
  "The server runs on another machine and reads the template file there. Edit it on that machine.";

// Settings reads the file again on focus, so a fix saved in the editor shows on return.
export function TemplateRow() {
  // A browser page has no command that reads the file, so its query never runs.
  if (!isTauri()) return <SettingRow title="Note template" subtitle={outsideApp} />;
  return <TemplateRowInApp />;
}

function TemplateRowInApp() {
  const row = useQuery({
    queryKey: ["desktop", "note-template"],
    queryFn: () => commands.noteTemplateRow(),
  });
  const open = useMutation({
    mutationFn: () => commands.openNoteTemplate(),
    onSettled: () => void row.refetch(),
  });
  if (row.data?.kind === "other_machine") {
    return <SettingRow title="Note template" subtitle={otherMachine} />;
  }
  const thisMac = row.data;
  const templateUse = thisMac?.template_use;
  const failure =
    row.error ?? open.error ?? (templateUse?.kind === "broken" ? templateUse.error : null);
  return (
    <SettingRow
      title="Note template"
      subtitle={
        thisMac === undefined ? (
          row.isError ? undefined : (
            <Skeleton className="mt-1 h-3 w-48" />
          )
        ) : (
          templateReason(thisMac.template_use, thisMac.path)
        )
      }
      control={
        <Button
          size="sm"
          disabled={thisMac === undefined}
          isPending={open.isPending}
          onClick={() => {
            open.mutate();
          }}
        >
          Open
        </Button>
      }
      detail={
        failure === null ? undefined : (
          <SettingError message={typeof failure === "string" ? failure : failureMessage(failure)} />
        )
      }
    />
  );
}
