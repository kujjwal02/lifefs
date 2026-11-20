import { cn, Dialog, Input, Kbd } from "@lifefs/ui";
import { useId, useState } from "react";
import { type AppCommand, matchCommands, useCommandList } from "./commands";

const groupTitles = {
  go: "Go to",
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
  // The search field keeps focus and drives the list (the combobox pattern), so rows are not tab stops.
  return (
    <button
      type="button"
      id={optionId}
      role="option"
      tabIndex={-1}
      aria-selected={isPicked}
      onClick={onRun}
      className={cn(
        "flex h-8 w-full items-center gap-2 rounded-sm px-2 text-left text-ink transition-colors duration-(--duration-press) hover:bg-tint-strong",
        isPicked && "bg-accent-soft text-accent hover:bg-accent-soft",
      )}
    >
      <span className="w-16 shrink-0 text-caption text-muted">{groupTitles[command.group]}</span>
      <span className="min-w-0 flex-1 truncate">{command.title}</span>
      {command.commandKey === null ? null : <Kbd>⌘{command.commandKey.toUpperCase()}</Kbd>}
    </button>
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

/** Cmd+K: every registered command, filtered as the user types. Enter runs the picked one. */
export function CommandPalette({ onClose }: { readonly onClose: () => void }) {
  const commands = useCommandList();
  const [query, setQuery] = useState("");
  const [pickedIndex, setPickedIndex] = useState(0);
  const matches = matchCommands(commands, query);
  const pickedCommand = matches[pickedIndex];
  const listId = useId();
  const run = (command: AppCommand | undefined) => {
    if (command === undefined) return;
    onClose();
    command.run();
  };
  const onKey = (event: React.KeyboardEvent) => {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setPickedIndex((index) => Math.min(index + 1, Math.max(matches.length - 1, 0)));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setPickedIndex((index) => Math.max(index - 1, 0));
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
    >
      {/* The dialog focuses its first field on open, so the search field needs no autoFocus. */}
      <div className="flex flex-col gap-2 pb-1">
        <Input
          role="combobox"
          aria-expanded
          aria-controls={listId}
          aria-autocomplete="list"
          {...(pickedCommand === undefined
            ? {}
            : { "aria-activedescendant": `${listId}-${pickedCommand.id}` })}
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
