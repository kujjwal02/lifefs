import { IconButton } from "@lifefs/ui";
import { IconPlus, IconX } from "@tabler/icons-react";
import { type ReactNode, useMemo } from "react";
import { type AppCommand, useCommands } from "../commands";
import { useChatSession } from "./chat-session";
import { Composer } from "./composer";
import { ConversationView } from "./conversation";

/** Ask: a chat about the owner's meetings, beside the current screen. */
export function AskPanel(props: { readonly onClose: () => void }): ReactNode {
  const { conversation, ask, stop, startNewChat } = useChatSession();
  const commands = useMemo<readonly AppCommand[]>(
    () => [
      {
        id: "ask.new_chat",
        title: "New chat",
        group: "ask",
        keywords: ["ask", "clear", "conversation", "reset"],
        commandKey: null,
        run: startNewChat,
      },
    ],
    [startNewChat],
  );
  useCommands(commands);

  return (
    <aside
      aria-label="Ask"
      className="flex h-full min-h-0 flex-col border-l border-line bg-surface"
    >
      <header className="flex h-11 shrink-0 items-center justify-between border-b border-line pr-2 pl-4">
        <h2 className="text-title font-semibold">Ask</h2>
        <div className="flex items-center gap-0.5">
          <IconButton
            label="New chat"
            variant="quiet"
            size="sm"
            icon={<IconPlus aria-hidden />}
            onClick={startNewChat}
          />
          <IconButton
            label="Close"
            variant="quiet"
            size="sm"
            icon={<IconX aria-hidden />}
            onClick={props.onClose}
          />
        </div>
      </header>
      <ConversationView conversation={conversation} />
      <Composer turn={conversation.turn} onAsk={ask} onStop={stop} />
    </aside>
  );
}
