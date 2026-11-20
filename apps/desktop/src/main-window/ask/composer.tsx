import { IconButton, Kbd, Textarea } from "@lifefs/ui";
import { IconArrowUp, IconPlayerStopFilled } from "@tabler/icons-react";
import { type KeyboardEvent, type ReactNode, useEffect, useRef, useState } from "react";
import type { ChatTurn } from "./turn";

function TurnControl({
  turn,
  canSend,
  onSend,
  onStop,
}: {
  readonly turn: ChatTurn;
  readonly canSend: boolean;
  readonly onSend: () => void;
  readonly onStop: () => void;
}): ReactNode {
  switch (turn.status) {
    case "idle":
    case "failed":
      return (
        <IconButton
          label="Send"
          variant="primary"
          size="sm"
          icon={<IconArrowUp aria-hidden />}
          disabled={!canSend}
          onClick={onSend}
        />
      );
    case "running":
      return (
        <IconButton
          label="Stop"
          size="sm"
          icon={<IconPlayerStopFilled aria-hidden />}
          onClick={onStop}
        />
      );
    case "cancelling":
      // Pending, not disabled: the button keeps focus while the server ends the turn.
      return (
        <IconButton
          label="Stopping"
          size="sm"
          icon={<IconPlayerStopFilled aria-hidden />}
          isPending
        />
      );
  }
}

function acceptsQuestion(turn: ChatTurn): boolean {
  switch (turn.status) {
    case "idle":
    case "failed":
      return true;
    case "running":
    case "cancelling":
      return false;
  }
}

/**
 * When a turn ends, Stop turns into a Send with nothing to send, which cannot hold focus. Focus
 * that was on it, or fell to the page, goes to the question box for the next question.
 */
function useFocusAtTurnEnd(isAccepting: boolean) {
  const field = useRef<HTMLTextAreaElement>(null);
  const control = useRef<HTMLDivElement>(null);
  const wasAccepting = useRef(isAccepting);
  useEffect(() => {
    const isTurnEnd = isAccepting && !wasAccepting.current;
    wasAccepting.current = isAccepting;
    if (!isTurnEnd) return;
    const focused = document.activeElement;
    if (focused === document.body || control.current?.contains(focused) === true) {
      field.current?.focus();
    }
  }, [isAccepting]);
  return { field, control };
}

/** The question box. Enter sends, Shift+Enter starts a new line. */
export function Composer({
  turn,
  onAsk,
  onStop,
}: {
  readonly turn: ChatTurn;
  readonly onAsk: (question: string) => void;
  readonly onStop: () => void;
}): ReactNode {
  const [draft, setDraft] = useState("");
  const question = draft.trim();
  const isAccepting = acceptsQuestion(turn);
  const canSend = isAccepting && question !== "";
  const { field, control } = useFocusAtTurnEnd(isAccepting);
  const send = () => {
    if (!canSend) return;
    onAsk(question);
    setDraft("");
  };
  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    // Enter also confirms an input-method candidate; that press is not a send.
    if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
    event.preventDefault();
    send();
  };
  return (
    <div className="flex flex-col gap-1.5 border-t border-line px-3 py-3">
      <div className="flex items-end gap-2">
        <Textarea
          ref={field}
          aria-label="Ask about your meetings"
          placeholder="Ask about your meetings"
          rows={2}
          value={draft}
          onChange={(event) => {
            setDraft(event.target.value);
          }}
          onKeyDown={onKeyDown}
          className="max-h-40 min-h-14 flex-1 resize-none"
        />
        <div ref={control} className="contents">
          <TurnControl turn={turn} canSend={canSend} onSend={send} onStop={onStop} />
        </div>
      </div>
      <p className="flex items-center gap-1 text-caption text-muted">
        <Kbd>Enter</Kbd> sends, <Kbd>Shift</Kbd>
        <Kbd>Enter</Kbd> adds a line
      </p>
    </div>
  );
}
