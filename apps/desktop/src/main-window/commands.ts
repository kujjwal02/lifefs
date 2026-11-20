// The one command registry of the main window. The Cmd+K palette lists it and the key handler
// runs it, so a screen adds an action in one place.
import { createContext, useContext, useEffect, useSyncExternalStore } from "react";
import type { KeyAccess } from "./shell-state";

type CommandGroup = "go" | "today" | "meeting" | "people" | "ask" | "app";

/** The palette lists groups in this order, whatever order the screens registered in. */
const commandGroups: readonly CommandGroup[] = ["go", "today", "meeting", "people", "ask", "app"];

export interface AppCommand {
  /** Stable and unique, for example `meeting.export`. */
  readonly id: string;
  readonly title: string;
  readonly group: CommandGroup;
  /** Extra words the palette matches. */
  readonly keywords: readonly string[];
  /** One key pressed with Cmd, for example `k` or `1`. `null` for palette only. */
  readonly commandKey: string | null;
  readonly run: () => void;
}

interface CommandRegistry {
  readonly add: (commands: readonly AppCommand[]) => () => void;
  readonly list: () => readonly AppCommand[];
  readonly subscribe: (onChange: () => void) => () => void;
}

export function createCommandRegistry(): CommandRegistry {
  let commands: readonly AppCommand[] = [];
  const listeners = new Set<() => void>();
  const publish = (next: readonly AppCommand[]) => {
    commands = next;
    for (const listener of listeners) listener();
  };
  return {
    add: (added) => {
      // Two owners of one id would replace each other's command and remove it on unmount.
      const taken = added.find((command) => commands.some((known) => known.id === command.id));
      if (taken !== undefined) {
        throw new Error(`command "${taken.id}": another screen already registered it`);
      }
      publish([...commands, ...added]);
      return () => {
        publish(commands.filter((command) => !added.includes(command)));
      };
    },
    list: () => commands,
    subscribe: (onChange) => {
      listeners.add(onChange);
      return () => {
        listeners.delete(onChange);
      };
    },
  };
}

export const CommandRegistryContext = createContext<CommandRegistry | null>(null);

function useRegistry(): CommandRegistry {
  const registry = useContext(CommandRegistryContext);
  if (registry === null) throw new Error("CommandRegistryContext: render inside the main window");
  return registry;
}

/**
 * Registers a screen's commands while it is mounted. Pass a memoised array (`useMemo`): a new
 * array each render registers again each render.
 */
export function useCommands(commands: readonly AppCommand[]): void {
  const registry = useRegistry();
  useEffect(() => registry.add(commands), [registry, commands]);
}

export function useCommandList(): readonly AppCommand[] {
  const registry = useRegistry();
  return useSyncExternalStore(registry.subscribe, registry.list);
}

/** Commands whose title or keywords hold every word of the query, in group order. */
export function matchCommands(commands: readonly AppCommand[], query: string): AppCommand[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const matches = commands.filter((command) => {
    const text = [command.title, ...command.keywords].join(" ").toLowerCase();
    return words.every((word) => text.includes(word));
  });
  // A stable sort keeps registration order inside a group.
  return matches.toSorted(
    (left, right) => commandGroups.indexOf(left.group) - commandGroups.indexOf(right.group),
  );
}

/** The one key that works while the palette is open: Cmd+K closes it. */
const PALETTE_KEY = "k";

/**
 * Runs the command whose key is pressed with Cmd alone. One listener serves every screen. While
 * the palette, a dialog or the leave prompt holds the keys, the screen behind takes none.
 */
export function useCommandKeys(access: KeyAccess): void {
  const commands = useCommandList();
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      // A held key repeats; a toggle such as Cmd+K would flicker.
      if (event.repeat || !event.metaKey || event.altKey || event.ctrlKey || event.shiftKey) {
        return;
      }
      const key = event.key.toLowerCase();
      switch (access) {
        case "all":
          break;
        case "palette_key":
          if (key !== PALETTE_KEY) return;
          break;
        case "none":
          return;
      }
      const command = commands.find((known) => known.commandKey === key);
      if (command === undefined) return;
      event.preventDefault();
      command.run();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
    };
  }, [commands, access]);
}
