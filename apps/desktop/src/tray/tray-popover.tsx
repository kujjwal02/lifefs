import { Button, Kbd, Tooltip } from "@lifefs/ui";
import { IconFolder, IconLayoutSidebar, IconListDetails, IconSettings } from "@tabler/icons-react";
import { useMutation } from "@tanstack/react-query";
import { isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { commands, events } from "../gen/bindings";
import { failureMessage } from "../server/api";
import { useNotesSettings } from "../server/queries";
import { NotesSection } from "./notes-section";
import { NowSection } from "./now-section";
import { ServerNotice, useServerFailure } from "./server-notice";
import { SourcesSection } from "./sources-section";
import { UploadsNotice } from "./uploads-notice";

/** How long a note row stays marked after its notification is clicked. */
const FOCUS_MS = 2_400;

/** ⌘, opens Settings, ⌥⌘I the inspector, Escape closes the popover. */
function useTrayKeys(): void {
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.metaKey && event.key === ",") void commands.openSettings("general");
      // Option changes `event.key`, so the physical key is read.
      else if (event.metaKey && event.altKey && event.code === "KeyI")
        void commands.openInspector();
      else if (event.key === "Escape") void commands.hideTray();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, []);
}

/** The meeting whose notification was just clicked, for a short highlight. */
function useFocusedNote(): string | null {
  const [meetingId, setMeetingId] = useState<string | null>(null);
  useEffect(() => {
    if (!isTauri()) return undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stop = events.focusNote.listen(({ payload }) => {
      setMeetingId(payload.meeting_id);
      clearTimeout(timer);
      timer = setTimeout(() => {
        setMeetingId(null);
      }, FOCUS_MS);
    });
    return () => {
      clearTimeout(timer);
      void stop.then((unlisten) => {
        unlisten();
      });
    };
  }, []);
  return meetingId;
}

function TrayFooter() {
  const settings = useNotesSettings();
  const openFolder = useMutation({
    mutationFn: (folder: string | null) => commands.openNotesFolder(folder),
  });
  return (
    <footer className="flex flex-col gap-1.5 px-3 py-2.5">
      <Button
        variant="ghost"
        size="sm"
        className="bg-tint"
        onClick={() => void commands.openMain({ view: "today" })}
      >
        <IconLayoutSidebar aria-hidden />
        Open lifefs
      </Button>
      <div className="grid grid-cols-3 gap-2">
        <Button
          variant="ghost"
          size="sm"
          className="bg-tint"
          onClick={() => {
            openFolder.mutate(settings.data?.folder ?? null);
          }}
        >
          <IconFolder aria-hidden />
          Notes
        </Button>
        <Tooltip side="top" content={<Kbd>⌥⌘I</Kbd>}>
          <Button
            variant="ghost"
            size="sm"
            className="bg-tint"
            onClick={() => void commands.openInspector()}
          >
            <IconListDetails aria-hidden />
            Inspector
          </Button>
        </Tooltip>
        <Tooltip side="top" content={<Kbd>⌘,</Kbd>}>
          <Button
            variant="ghost"
            size="sm"
            className="bg-tint"
            onClick={() => void commands.openSettings("general")}
          >
            <IconSettings aria-hidden />
            Settings
          </Button>
        </Tooltip>
      </div>
      {openFolder.isError ? (
        <p role="alert" className="text-caption text-danger">
          {failureMessage(openFolder.error)}
        </p>
      ) : null}
    </footer>
  );
}

/** The menu bar popover: the live call, sources, the last notes and the way out to each window. */
export function TrayPopover() {
  useTrayKeys();
  const focusedMeetingId = useFocusedNote();
  const failure = useServerFailure();
  return (
    <main className="flex min-h-dvh flex-col bg-(--frost) text-body text-ink select-none">
      {failure === null ? (
        <>
          <UploadsNotice />
          <NowSection />
          <SourcesSection />
          <NotesSection focusedMeetingId={focusedMeetingId} />
        </>
      ) : (
        <ServerNotice failure={failure} />
      )}
      <TrayFooter />
    </main>
  );
}
