// One chat for the life of the Ask panel: creates it on the first question, streams each turn
// into the conversation, and stops a turn on the server as well as in the window.
import { type RefObject, useCallback, useEffect, useRef } from "react";
import { failureMessage } from "../../server/api";
import type { LibraryClient } from "../client/api";
import { useLibraryClient } from "../client/queries";
import { type Conversation, type TurnEvent, useConversation } from "./turn";

export interface ChatSession {
  readonly conversation: Conversation;
  readonly ask: (question: string) => void;
  readonly stop: () => void;
  readonly startNewChat: () => void;
}

/** What a turn reads and writes while it runs: the client, the reducer and the session's refs. */
interface TurnContext {
  readonly client: LibraryClient;
  readonly dispatch: (event: TurnEvent) => void;
  readonly chatIdRef: RefObject<string | null>;
  /** The stream of the turn in flight. `null` between turns. */
  readonly streamRef: RefObject<AbortController | null>;
}

function startTurn(question: string, { client, dispatch, chatIdRef, streamRef }: TurnContext) {
  const { api, sendTurn } = client;
  const stream = new AbortController();
  streamRef.current = stream;
  dispatch({ type: "question_sent", text: question });
  // A stopped or replaced stream reports nothing: `stop` and `startNewChat` own that ending.
  const isCurrent = () => streamRef.current === stream && !stream.signal.aborted;
  const finish = (event: TurnEvent) => {
    if (!isCurrent()) return;
    streamRef.current = null;
    dispatch(event);
  };
  const run = async () => {
    const chatId = chatIdRef.current ?? (await api.createChat(null, stream.signal)).id;
    if (!isCurrent()) return;
    chatIdRef.current = chatId;
    await sendTurn(
      { chatId, text: question },
      (event) => {
        if (!isCurrent()) return;
        dispatch({ type: "server_event", event });
        // The turn is over before the stream closes, and the next question must not wait.
        if (event.event === "message_end" || event.event === "error") streamRef.current = null;
      },
      stream.signal,
    );
    finish({ type: "stream_closed" });
  };
  run().catch((error: unknown) => {
    finish({ type: "request_failed", message: failureMessage(error) });
  });
}

function stopTurn(
  stream: AbortController,
  { client, dispatch, chatIdRef, streamRef }: TurnContext,
) {
  dispatch({ type: "stop_requested" });
  stream.abort();
  const settle = (event: TurnEvent) => {
    if (streamRef.current !== stream) return;
    streamRef.current = null;
    dispatch(event);
  };
  const chatId = chatIdRef.current;
  // No chat yet means the server never saw the turn, so there is nothing to cancel there.
  if (chatId === null) {
    settle({ type: "stop_confirmed" });
    return;
  }
  client.api.cancelTurn({ chatId }).then(
    () => {
      settle({ type: "stop_confirmed" });
    },
    (error: unknown) => {
      settle({ type: "request_failed", message: failureMessage(error) });
    },
  );
}

export function useChatSession(): ChatSession {
  const { api, sendTurn } = useLibraryClient();
  const [conversation, dispatch] = useConversation();
  const chatIdRef = useRef<string | null>(null);
  const streamRef = useRef<AbortController | null>(null);

  const ask = useCallback(
    (question: string) => {
      if (streamRef.current !== null) return;
      startTurn(question, { client: { api, sendTurn }, dispatch, chatIdRef, streamRef });
    },
    [api, sendTurn, dispatch],
  );

  const stop = useCallback(() => {
    const stream = streamRef.current;
    if (stream === null) return;
    stopTurn(stream, { client: { api, sendTurn }, dispatch, chatIdRef, streamRef });
  }, [api, sendTurn, dispatch]);

  /** Drops the turn in flight without a report: the conversation it belongs to is gone. */
  const abandonTurn = useCallback(() => {
    const stream = streamRef.current;
    const chatId = chatIdRef.current;
    streamRef.current = null;
    if (stream === null) return;
    stream.abort();
    if (chatId === null) return;
    // The chat is discarded, so a refused cancel has no screen to show it on.
    api.cancelTurn({ chatId }).catch(() => undefined);
  }, [api]);

  const startNewChat = useCallback(() => {
    abandonTurn();
    chatIdRef.current = null;
    dispatch({ type: "conversation_cleared" });
  }, [abandonTurn, dispatch]);

  // A closed panel must not leave a turn running on the server.
  useEffect(() => abandonTurn, [abandonTurn]);

  return { conversation, ask, stop, startNewChat };
}
