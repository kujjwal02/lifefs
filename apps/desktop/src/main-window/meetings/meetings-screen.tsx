// The meetings screen: search, the meeting list and the delete flow.
import { Confirm, Input, Kbd } from "@lifefs/ui";
import { IconSearch } from "@tabler/icons-react";
import { type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { failureMessage } from "../../server/api";
import { useDeleteMeeting } from "../client/queries";
import type { MeetingSummary } from "../client/schema";
import type { AppCommand } from "../commands";
import { useCommands } from "../commands";
import { MeetingResults } from "./meeting-results";

const SEARCH_DEBOUNCE_MS = 250;

/** The delete dialog holds the meeting it asks about, so no row can be deleted by a stale id. */
type DeletePrompt =
  | { readonly step: "closed" }
  | { readonly step: "confirming"; readonly meeting: MeetingSummary };

/** The text, once the person has stopped typing, so each keystroke is not a server search. */
function useSettledText(text: string, delayMs: number): string {
  const [settledText, setSettledText] = useState(text);
  useEffect(() => {
    const timer = window.setTimeout(() => {
      setSettledText(text);
    }, delayMs);
    return () => {
      window.clearTimeout(timer);
    };
  }, [text, delayMs]);
  return settledText;
}

function SearchBox({
  inputRef,
  text,
  onText,
}: {
  readonly inputRef: RefObject<HTMLInputElement | null>;
  readonly text: string;
  readonly onText: (text: string) => void;
}) {
  return (
    <div className="relative flex items-center">
      <IconSearch
        size={16}
        aria-hidden
        className="pointer-events-none absolute left-2.5 text-muted"
      />
      <Input
        ref={inputRef}
        type="search"
        aria-label="Search meetings"
        placeholder="Search titles"
        value={text}
        onChange={(event) => {
          onText(event.target.value);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") onText("");
        }}
        className="w-full pr-12 pl-8"
      />
      <span className="pointer-events-none absolute right-2 flex items-center gap-0.5">
        <Kbd>⌘</Kbd>
        <Kbd>F</Kbd>
      </span>
    </div>
  );
}

function DeleteConfirm({
  prompt,
  onClose,
  onConfirm,
}: {
  readonly prompt: DeletePrompt;
  readonly onClose: () => void;
  readonly onConfirm: (meetingId: string) => void;
}) {
  switch (prompt.step) {
    case "closed":
      return null;
    case "confirming":
      return (
        <Confirm
          open
          onOpenChange={(isOpen) => {
            if (!isOpen) onClose();
          }}
          title={`Delete "${prompt.meeting.title === "" ? "Untitled meeting" : prompt.meeting.title}"?`}
          description="lifefs removes the meeting, its transcript and its note. This cannot be undone."
          action="Delete meeting"
          tone="danger"
          onConfirm={() => {
            onConfirm(prompt.meeting.id);
            onClose();
          }}
        />
      );
  }
}

function useSearchCommand(searchInput: RefObject<HTMLInputElement | null>) {
  const screenCommands = useMemo<readonly AppCommand[]>(
    () => [
      {
        id: "meetings.search",
        title: "Search meetings",
        group: "meeting",
        keywords: ["find", "filter"],
        commandKey: "f",
        run: () => {
          searchInput.current?.focus();
          searchInput.current?.select();
        },
      },
    ],
    [searchInput],
  );
  useCommands(screenCommands);
}

/** Every meeting, newest first, grouped by IST day, with search and delete. */
export function MeetingsScreen(): ReactNode {
  const [searchText, setSearchText] = useState("");
  const [deletePrompt, setDeletePrompt] = useState<DeletePrompt>({ step: "closed" });
  const searchInput = useRef<HTMLInputElement>(null);
  const query = useSettledText(searchText.trim(), SEARCH_DEBOUNCE_MS);
  const deleteMeeting = useDeleteMeeting();

  useSearchCommand(searchInput);

  return (
    <div className="h-full overflow-y-auto px-6 py-5">
      <div className="flex flex-col gap-5">
        <h1 className="text-heading">Meetings</h1>
        <SearchBox inputRef={searchInput} text={searchText} onText={setSearchText} />
        {deleteMeeting.isError ? (
          <p role="alert" className="text-caption text-danger">
            {failureMessage(deleteMeeting.error)}
          </p>
        ) : null}
        <MeetingResults
          query={query}
          onClearSearch={() => {
            setSearchText("");
          }}
          onDelete={(meeting) => {
            setDeletePrompt({ step: "confirming", meeting });
          }}
        />
      </div>
      <DeleteConfirm
        prompt={deletePrompt}
        onClose={() => {
          setDeletePrompt({ step: "closed" });
        }}
        onConfirm={(meetingId) => {
          deleteMeeting.mutate(meetingId);
        }}
      />
    </div>
  );
}
