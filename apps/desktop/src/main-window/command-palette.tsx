import { Dialog, Input, Kbd, ListboxOption } from "@lifefs/ui";
import { type KeyboardEvent, useEffect, useId, useRef, useState } from "react";
import { type AppCommand, matchCommands, useCommandList } from "./commands";

const groupTitles = {
  go: "Go to",
  today: "Today",
  meeting: "Meeting",
  ask: "Ask",
  people: "People",
  app: "lifefs",
} as const satisfies Record<AppCommand["group"], string>;

function CommandRow({
  optionId,
  command,
  isPicked,
  onRun,
}: {
  readonly optionId: string;
  readonly command: AppCommand;
  readonly isPicked: boolean;
  readonly onRun: () => void;
}) {
  return (
    <ListboxOption id={optionId} isPicked={isPicked} onChoose={onRun}>
      <span className="w-16 shrink-0 text-caption text-muted">{groupTitles[command.group]}</span>
      <span className="min-w-0 flex-1 truncate">{command.title}</span>
      {command.commandKey === null ? null : <Kbd>⌘{command.commandKey.toUpperCase()}</Kbd>}
    </ListboxOption>
  );
}

function CommandList({
  listId,
  matches,
  pickedIndex,
  onRun,
}: {
  readonly listId: string;
  readonly matches: readonly AppCommand[];
  readonly pickedIndex: number;
  readonly onRun: (command: AppCommand) => void;
}) {
  return (
    <div
      id={listId}
      role="listbox"
      aria-label="Commands"
      className="flex max-h-80 flex-col overflow-y-auto"
    >
      {matches.length === 0 ? (
        <p className="px-2 py-3 text-muted">No command matches.</p>
      ) : (
        matches.map((command, index) => (
          <CommandRow
            key={command.id}
            optionId={`${listId}-${command.id}`}
            command={command}
            isPicked={index === pickedIndex}
            onRun={() => {
              onRun(command);
            }}
          />
        ))
      )}
    </div>
  );
}

/** The picked option's id, scrolled into view whenever the pick moves. */
function usePickedInView(listId: string, picked: AppCommand | undefined): string | undefined {
  const pickedId = picked === undefined ? undefined : `${listId}-${picked.id}`;
  useEffect(() => {
    if (pickedId === undefined) return;
    document.getElementById(pickedId)?.scrollIntoView({ block: "nearest" });
  }, [pickedId]);
  return pickedId;
}

/** Cmd+K: every registered command, filtered as the user types. Enter runs the picked one. */
export function CommandPalette({ onClose }: { readonly onClose: () => void }) {
  const commands = useCommandList();
  const [query, setQuery] = useState("");
  const [wantedIndex, setPickedIndex] = useState(0);
  const matches = matchCommands(commands, query);
  // The list can shrink under the pick when a screen drops its commands, so the pick is clamped.
  const pickedIndex = Math.max(0, Math.min(wantedIndex, matches.length - 1));
  const pickedCommand = matches[pickedIndex];
  const listId = useId();
  const pickedId = usePickedInView(listId, pickedCommand);
  // A command runs once the palette has closed. While it is open it holds focus, so a command
  // that focuses a field, such as Search meetings, would lose it.
  const chosen = useRef<AppCommand | null>(null);
  const run = (command: AppCommand | undefined) => {
    if (command === undefined) return;
    chosen.current = command;
    onClose();
  };
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setPickedIndex(Math.min(pickedIndex + 1, Math.max(matches.length - 1, 0)));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setPickedIndex(Math.max(pickedIndex - 1, 0));
    } else if (event.key === "Enter") {
      event.preventDefault();
      run(pickedCommand);
    }
  };
  return (
    <Dialog
      open
      onOpenChange={(isOpen) => {
        if (!isOpen) onClose();
      }}
      title="Commands"
      onClosed={() => {
        chosen.current?.run();
      }}
    >
      {/* The dialog focuses its first field on open, so the search field needs no autoFocus. */}
      <div className="flex flex-col gap-2 pb-1">
        <Input
          role="combobox"
          aria-expanded
          aria-controls={listId}
          aria-autocomplete="list"
          {...(pickedId === undefined ? {} : { "aria-activedescendant": pickedId })}
          onKeyDown={onKey}
          aria-label="Search commands"
          placeholder="Type a command"
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setPickedIndex(0);
          }}
        />
        <CommandList listId={listId} matches={matches} pickedIndex={pickedIndex} onRun={run} />
      </div>
    </Dialog>
  );
}
