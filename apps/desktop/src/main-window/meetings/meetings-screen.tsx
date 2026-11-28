// The meetings screen: search, the meeting list and the delete flow.
import { Input, Kbd, Page } from "@lifefs/ui";
import { IconSearch } from "@tabler/icons-react";
import { type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { failureMessage } from "../../server/api";
import { useDeleteMeeting } from "../client/queries";
import { type AppCommand, useCommands } from "../commands";
import { closedPrompt, DeleteMeetingConfirm, type DeletePrompt } from "./delete-meeting";
import { MeetingResults } from "./meeting-results";
import { UndoDeleteNotice, useMeetingDeleted } from "./undo-delete";

const SEARCH_DEBOUNCE_MS = 250;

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
      <IconSearch aria-hidden className="pointer-events-none absolute left-2.5 size-4 text-muted" />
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

const meetingsView = { view: "meetings" } as const;

/** Every meeting, newest first, grouped by day in the shown zone, with search and delete. */
export function MeetingsScreen(): ReactNode {
  const [searchText, setSearchText] = useState("");
  const [deletePrompt, setDeletePrompt] = useState<DeletePrompt>(closedPrompt);
  const searchInput = useRef<HTMLInputElement>(null);
  const results = useRef<HTMLDivElement>(null);
  const query = useSettledText(searchText.trim(), SEARCH_DEBOUNCE_MS);
  const deleteMeeting = useDeleteMeeting(useMeetingDeleted(meetingsView));

  useSearchCommand(searchInput);

  return (
    <Page title="Meetings">
      <div className="flex flex-col gap-5">
        <SearchBox inputRef={searchInput} text={searchText} onText={setSearchText} />
        <UndoDeleteNotice deleteScope={results} focusAfterRestore={searchInput} />
        {deleteMeeting.isError ? (
          <p role="alert" className="text-caption text-danger">
            {failureMessage(deleteMeeting.error)}
          </p>
        ) : null}
        <div ref={results} className="contents">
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
      </div>
      <DeleteMeetingConfirm
        prompt={deletePrompt}
        onClose={() => {
          setDeletePrompt(closedPrompt);
        }}
        onConfirm={(meeting) => {
          deleteMeeting.mutate(meeting);
        }}
      />
    </Page>
  );
}
