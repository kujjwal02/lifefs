// The lifecycle of one chat turn in the Ask panel. It mirrors the server's `ChatTurn`, so the
// panel and the server agree on when a question may be sent or stopped. The turn in flight
// holds its stream, so "a turn is in flight" has one source.
import type { ChatEvent, Citation } from "../client/schema";

export type ChatTurn =
  | { readonly status: "idle" }
  | { readonly status: "running"; readonly stream: AbortController }
  | { readonly status: "cancelling"; readonly stream: AbortController }
  | { readonly status: "failed"; readonly message: string };

/** How an answer ended. The server's citation list arrives with `complete`. */
type AnswerEnd =
  | { readonly kind: "streaming" }
  | {
      readonly kind: "complete";
      readonly citations: readonly Citation[];
      /** Marks the server removed because no stored transcript line matches them. */
      readonly droppedCitationCount: number;
    }
  | { readonly kind: "stopped" }
  | { readonly kind: "failed" };

export type ChatMessage =
  | { readonly role: "owner"; readonly text: string }
  | {
      readonly role: "assistant";
      readonly text: string;
      /** Names of the tools that run now, in start order. */
      readonly runningTools: readonly string[];
      /** Names of the tools that failed during this answer. */
      readonly failedTools: readonly string[];
      readonly end: AnswerEnd;
    };

export type AssistantMessage = Extract<ChatMessage, { role: "assistant" }>;

export interface Conversation {
  readonly turn: ChatTurn;
  readonly messages: readonly ChatMessage[];
}

/** Events of one turn carry its stream, so a late event of an ended turn changes nothing. */
export type TurnEvent =
  | { readonly type: "question_sent"; readonly text: string; readonly stream: AbortController }
  | { readonly type: "server_event"; readonly stream: AbortController; readonly event: ChatEvent }
  | { readonly type: "stop_requested"; readonly stream: AbortController }
  /** The server had no turn to stop, or never saw this one. */
  | { readonly type: "stop_confirmed"; readonly stream: AbortController }
  /** The stream ended. After `message_end` or `error` it changes nothing. */
  | { readonly type: "stream_closed"; readonly stream: AbortController }
  | { readonly type: "request_failed"; readonly stream: AbortController; readonly message: string }
  | { readonly type: "conversation_cleared" };

const CUT_SHORT = "The answer stopped before it finished. Ask again.";

export const emptyConversation: Conversation = { turn: { status: "idle" }, messages: [] };

function withAnswer(
  conversation: Conversation,
  change: (answer: AssistantMessage) => AssistantMessage,
): Conversation {
  const answer = conversation.messages.at(-1);
  if (answer?.role !== "assistant") return conversation;
  return { ...conversation, messages: [...conversation.messages.slice(0, -1), change(answer)] };
}

function withoutFirst(tools: readonly string[], tool: string): readonly string[] {
  const position = tools.indexOf(tool);
  return position === -1 ? tools : tools.filter((_, index) => index !== position);
}

/** Ends the turn: no tool runs once the turn is over. */
function ended(conversation: Conversation, turn: ChatTurn, end: AnswerEnd): Conversation {
  return {
    ...withAnswer(conversation, (answer) => ({ ...answer, runningTools: [], end })),
    turn,
  };
}

function afterToolEnd(
  answer: AssistantMessage,
  event: Extract<ChatEvent, { type: "tool_end" }>,
): AssistantMessage {
  const runningTools = withoutFirst(answer.runningTools, event.tool);
  switch (event.outcome) {
    case "succeeded":
      return { ...answer, runningTools };
    case "failed":
      return { ...answer, runningTools, failedTools: [...answer.failedTools, event.tool] };
  }
}

function afterServerEvent(conversation: Conversation, event: ChatEvent): Conversation {
  switch (event.type) {
    case "delta":
      return withAnswer(conversation, (answer) => ({ ...answer, text: answer.text + event.text }));
    case "tool_start":
      return withAnswer(conversation, (answer) => ({
        ...answer,
        runningTools: [...answer.runningTools, event.tool],
      }));
    case "tool_end":
      return withAnswer(conversation, (answer) => afterToolEnd(answer, event));
    case "message_end":
      return ended(
        conversation,
        { status: "idle" },
        {
          kind: "complete",
          citations: event.citations,
          droppedCitationCount: event.dropped_citation_count,
        },
      );
    case "error":
      // The server ends a stopped turn with `cancelled`; that is the owner's choice, not a fault.
      return event.code === "cancelled"
        ? ended(conversation, { status: "idle" }, { kind: "stopped" })
        : ended(conversation, { status: "failed", message: event.message }, { kind: "failed" });
  }
}

function afterQuestion(
  conversation: Conversation,
  text: string,
  stream: AbortController,
): Conversation {
  return {
    turn: { status: "running", stream },
    messages: [
      ...conversation.messages,
      { role: "owner", text },
      {
        role: "assistant",
        text: "",
        runningTools: [],
        failedTools: [],
        end: { kind: "streaming" },
      },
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
      return { ...conversation, turn: { status: "cancelling", stream: event.stream } };
    case "stream_closed":
      // A stream that closes before `message_end` or `error` cut the answer short.
      return ended(conversation, { status: "failed", message: CUT_SHORT }, { kind: "failed" });
    case "request_failed":
      return ended(conversation, { status: "failed", message: event.message }, { kind: "failed" });
    case "conversation_cleared":
      return emptyConversation;
  }
}

/** While a stop is on its way, only the turn's ending counts: late text is not shown. */
function endWhileCancelling(conversation: Conversation, event: ChatEvent): Conversation {
  switch (event.type) {
    case "delta":
    case "tool_start":
    case "tool_end":
      return conversation;
    // The answer finished before the stop reached the server, so it is shown whole.
    case "message_end":
    case "error":
      return afterServerEvent(conversation, event);
  }
}

function whileCancelling(conversation: Conversation, event: TurnEvent): Conversation {
  switch (event.type) {
    case "question_sent":
    case "stop_requested":
      return conversation;
    // The server ends a stopped turn with `error: cancelled`; until then it still runs.
    case "server_event":
      return endWhileCancelling(conversation, event.event);
    case "stop_confirmed":
    case "stream_closed":
      return ended(conversation, { status: "idle" }, { kind: "stopped" });
    case "request_failed":
      return ended(conversation, { status: "failed", message: event.message }, { kind: "failed" });
    case "conversation_cleared":
      return emptyConversation;
  }
}

function whileAtRest(conversation: Conversation, event: TurnEvent): Conversation {
  switch (event.type) {
    case "question_sent":
      return afterQuestion(conversation, event.text, event.stream);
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

/** Whether an event belongs to the turn in flight. A cleared conversation belongs to none. */
function belongsToTurn(turn: ChatTurn, event: TurnEvent): boolean {
  switch (event.type) {
    case "question_sent":
    case "conversation_cleared":
      return true;
    case "server_event":
    case "stop_requested":
    case "stop_confirmed":
    case "stream_closed":
    case "request_failed":
      return (
        (turn.status === "running" || turn.status === "cancelling") && turn.stream === event.stream
      );
  }
}

/** The conversation after one event. An event that does not fit the turn changes nothing. */
export function step(current: Conversation, event: TurnEvent): Conversation {
  if (!belongsToTurn(current.turn, event)) return current;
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
