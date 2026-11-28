// One chat for the life of the main window: created on the first question, streamed turn by
// turn into the conversation, and stopped on the server as well as in the window. It lives
// outside React, so the conversation stays while the Ask panel is closed, and `ask` reads the
// turn in flight synchronously, with no second copy to disagree.
import { createContext, useContext, useSyncExternalStore } from "react";
import { failureMessage } from "../../server/api";
import { reportFailure } from "../../shell/webview-failure";
import type { LibraryClient } from "../client/api";
import { type Conversation, emptyConversation, step, type TurnEvent } from "./turn";

/** Whether the server holds a chat for this conversation yet. */
type ServerChat =
  | { readonly status: "not_created" }
  | { readonly status: "created"; readonly chatId: string };

interface ChatSession {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly conversation: () => Conversation;
  readonly ask: (question: string) => void;
  readonly stop: () => void;
  readonly startNewChat: () => void;
}

/** The session's state and the only ways it changes. */
interface SessionCell {
  readonly client: LibraryClient;
  readonly conversation: () => Conversation;
  readonly chat: () => ServerChat;
  readonly setChat: (chat: ServerChat) => void;
  readonly dispatch: (event: TurnEvent) => void;
}

async function chatIdFor(cell: SessionCell, stream: AbortController): Promise<string> {
  const chat = cell.chat();
  if (chat.status === "created") return chat.chatId;
  const created = await cell.client.api.createChat(null, stream.signal);
  // A chat made for a dropped turn belongs to a conversation that is gone.
  if (!stream.signal.aborted) cell.setChat({ status: "created", chatId: created.id });
  return created.id;
}

function askQuestion(cell: SessionCell, question: string): void {
  const { status } = cell.conversation().turn;
  if (status === "running" || status === "cancelling") return;
  const stream = new AbortController();
  cell.dispatch({ type: "question_sent", text: question, stream });
  const run = async () => {
    const chatId = await chatIdFor(cell, stream);
    await cell.client.sendTurn(
      { chatId, text: question },
      (event) => {
        cell.dispatch({ type: "server_event", stream, event });
      },
      stream.signal,
    );
    cell.dispatch({ type: "stream_closed", stream });
  };
  run().catch((error: unknown) => {
    // A stopped or dropped stream rejects; `stop` and `startNewChat` report that ending.
    if (stream.signal.aborted) return;
    cell.dispatch({ type: "request_failed", stream, message: failureMessage(error) });
  });
}

function stopTurn(cell: SessionCell): void {
  const { turn } = cell.conversation();
  if (turn.status !== "running") return;
  const { stream } = turn;
  cell.dispatch({ type: "stop_requested", stream });
  const chat = cell.chat();
  // No chat yet means the server never saw the turn, so there is nothing to cancel there.
  if (chat.status === "not_created") {
    stream.abort();
    cell.dispatch({ type: "stop_confirmed", stream });
    return;
  }
  // The stream stays open: the server ends the turn on it with `error: cancelled`, and a new
  // question before that would be refused because the turn still runs.
  cell.client.api.cancelTurn({ chatId: chat.chatId }).then(
    (outcome) => {
      if (outcome === "stopping") return;
      stream.abort();
      cell.dispatch({ type: "stop_confirmed", stream });
    },
    (error: unknown) => {
      reportFailure("cancel_refused");
      stream.abort();
      cell.dispatch({ type: "request_failed", stream, message: failureMessage(error) });
    },
  );
}

/** Drops the turn in flight without a report: no screen waits for its ending. */
function abandonTurn(cell: SessionCell): void {
  const { turn } = cell.conversation();
  if (turn.status !== "running" && turn.status !== "cancelling") return;
  turn.stream.abort();
  const chat = cell.chat();
  if (chat.status === "not_created") return;
  // The turn's ending has no screen to show on, so a refused cancel goes to the log only.
  cell.client.api.cancelTurn({ chatId: chat.chatId }).catch(() => {
    reportFailure("cancel_refused");
  });
}

export function createChatSession(client: LibraryClient): ChatSession {
  let conversation = emptyConversation;
  let chat: ServerChat = { status: "not_created" };
  const listeners = new Set<() => void>();
  const cell: SessionCell = {
    client,
    conversation: () => conversation,
    chat: () => chat,
    setChat: (next) => {
      chat = next;
    },
    dispatch: (event) => {
      const next = step(conversation, event);
      if (next === conversation) return;
      conversation = next;
      for (const listener of listeners) listener();
    },
  };
  return {
    subscribe: (onChange) => {
      listeners.add(onChange);
      return () => {
        listeners.delete(onChange);
      };
    },
    conversation: cell.conversation,
    ask: (question) => {
      askQuestion(cell, question);
    },
    stop: () => {
      stopTurn(cell);
    },
    startNewChat: () => {
      abandonTurn(cell);
      chat = { status: "not_created" };
      cell.dispatch({ type: "conversation_cleared" });
    },
  };
}

export const ChatSessionContext = createContext<ChatSession | null>(null);

export function useChatSession(): ChatSession {
  const session = useContext(ChatSessionContext);
  if (session === null) throw new Error("ChatSessionContext: render inside the main window");
  return session;
}

export function useConversation(session: ChatSession): Conversation {
  return useSyncExternalStore(session.subscribe, session.conversation);
}
