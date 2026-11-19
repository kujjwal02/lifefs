// The lifecycle of one chat turn in the Ask panel. It mirrors the server's `ChatTurn`, so the
// panel and the server agree on when a question may be sent or stopped.
import { useReducer } from "react";
import type { ChatEvent } from "../client/schema";

export type ChatTurn =
  | { readonly status: "idle" }
  | { readonly status: "running" }
  | { readonly status: "cancelling" }
  | { readonly status: "failed"; readonly message: string };

export interface ChatMessage {
  readonly role: "owner" | "assistant";
  readonly text: string;
  /** Names of the tools that run now, in start order. */
  readonly tools: readonly string[];
}

export interface Conversation {
  readonly turn: ChatTurn;
  readonly messages: readonly ChatMessage[];
}

export type TurnEvent =
  | { readonly type: "question_sent"; readonly text: string }
  | { readonly type: "server_event"; readonly event: ChatEvent }
  | { readonly type: "stop_requested" }
  /** The server confirmed the stop. */
  | { readonly type: "stop_confirmed" }
  /** The stream ended. After `message_end` or `error` it changes nothing. */
  | { readonly type: "stream_closed" }
  | { readonly type: "request_failed"; readonly message: string }
  | { readonly type: "conversation_cleared" };

export const emptyConversation: Conversation = { turn: { status: "idle" }, messages: [] };

function withAnswer(
  conversation: Conversation,
  change: (answer: ChatMessage) => ChatMessage,
): Conversation {
  const answer = conversation.messages.at(-1);
  if (answer === undefined || answer.role !== "assistant") return conversation;
  return { ...conversation, messages: [...conversation.messages.slice(0, -1), change(answer)] };
}

function withoutFirst(tools: readonly string[], tool: string): readonly string[] {
  const position = tools.indexOf(tool);
  return position === -1 ? tools : tools.filter((_, index) => index !== position);
}

/** Ends the turn: no tool runs once the turn is over. */
function ended(conversation: Conversation, turn: ChatTurn): Conversation {
  return { ...withAnswer(conversation, (answer) => ({ ...answer, tools: [] })), turn };
}

function afterServerEvent(conversation: Conversation, event: ChatEvent): Conversation {
  switch (event.event) {
    case "delta":
      return withAnswer(conversation, (answer) => ({ ...answer, text: answer.text + event.text }));
    case "tool_start":
      return withAnswer(conversation, (answer) => ({
        ...answer,
        tools: [...answer.tools, event.tool],
      }));
    case "tool_end":
      return withAnswer(conversation, (answer) => ({
        ...answer,
        tools: withoutFirst(answer.tools, event.tool),
      }));
    case "message_end":
      return ended(conversation, { status: "idle" });
    case "error":
      return ended(conversation, { status: "failed", message: event.message });
  }
}

function afterQuestion(conversation: Conversation, text: string): Conversation {
  return {
    turn: { status: "running" },
    messages: [
      ...conversation.messages,
      { role: "owner", text, tools: [] },
      { role: "assistant", text: "", tools: [] },
    ],
  };
}

function whileRunning(conversation: Conversation, event: TurnEvent): Conversation {
  switch (event.type) {
    case "question_sent":
    case "stop_confirmed":
      return conversation;
    case "server_event":
      return afterServerEvent(conversation, event.event);
    case "stop_requested":
      return { ...conversation, turn: { status: "cancelling" } };
    case "stream_closed":
      return ended(conversation, { status: "idle" });
    case "request_failed":
      return ended(conversation, { status: "failed", message: event.message });
    case "conversation_cleared":
      return emptyConversation;
  }
}

function whileCancelling(conversation: Conversation, event: TurnEvent): Conversation {
  switch (event.type) {
    case "question_sent":
    case "stop_requested":
    // The owner asked to stop, so text that arrives late is not shown.
    case "server_event":
      return conversation;
    case "stop_confirmed":
    case "stream_closed":
      return ended(conversation, { status: "idle" });
    case "request_failed":
      return ended(conversation, { status: "failed", message: event.message });
    case "conversation_cleared":
      return emptyConversation;
  }
}

function whileAtRest(conversation: Conversation, event: TurnEvent): Conversation {
  switch (event.type) {
    case "question_sent":
      return afterQuestion(conversation, event.text);
    case "server_event":
    case "stop_requested":
    case "stop_confirmed":
    case "stream_closed":
    case "request_failed":
      return conversation;
    case "conversation_cleared":
      return emptyConversation;
  }
}

/** The conversation after one event. An event that does not fit the turn changes nothing. */
export function step(current: Conversation, event: TurnEvent): Conversation {
  switch (current.turn.status) {
    case "idle":
    case "failed":
      return whileAtRest(current, event);
    case "running":
      return whileRunning(current, event);
    case "cancelling":
      return whileCancelling(current, event);
  }
}

export function useConversation(): [Conversation, (event: TurnEvent) => void] {
  return useReducer(step, emptyConversation);
}
