// One chat for the life of the Ask panel: creates it on the first question, streams each turn
// into the conversation, and stops a turn on the server as well as in the window.
import { useCallback, useEffect, useRef } from "react";
import { failureMessage } from "../../server/api";
import { useLibraryClient } from "../client/queries";
import { type Conversation, type TurnEvent, useConversation } from "./turn";

export interface ChatSession {
  readonly conversation: Conversation;
  readonly ask: (question: string) => void;
  readonly stop: () => void;
  readonly startNewChat: () => void;
}

export function useChatSession(): ChatSession {
  const { api, sendTurn } = useLibraryClient();
  const [conversation, dispatch] = useConversation();
  const chatIdRef = useRef<string | null>(null);
  /** The stream of the turn in flight. `null` between turns. */
  const streamRef = useRef<AbortController | null>(null);

  const ask = useCallback(
    (question: string) => {
      if (streamRef.current !== null) return;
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
    },
    [api, sendTurn, dispatch],
  );

  const stop = useCallback(() => {
    const stream = streamRef.current;
    if (stream === null) return;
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
    api.cancelTurn({ chatId }).then(
      () => {
        settle({ type: "stop_confirmed" });
      },
      (error: unknown) => {
        settle({ type: "request_failed", message: failureMessage(error) });
      },
    );
  }, [api, dispatch]);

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
