import { Empty } from "@lifefs/ui";
import { IconMessageCircle } from "@tabler/icons-react";
import { type ReactNode, useEffect, useRef } from "react";
import { CitationChip } from "./citation-chip";
import { splitCitations } from "./citations";
import type { ChatMessage, ChatTurn, Conversation } from "./turn";

/** Within this distance of the end, new text keeps the view at the end. */
const stickToEndPx = 48;

const toolActivity: Readonly<Record<string, string>> = {
  search_meetings: "Searching meetings…",
  list_meetings: "Listing meetings…",
  get_meeting: "Reading a meeting…",
  get_transcript: "Reading a transcript…",
  get_note: "Reading a note…",
  edit_note: "Editing a note…",
  stop_recording: "Stopping the recording…",
};

function Answer({ message }: { readonly message: ChatMessage }): ReactNode {
  return (
    <div className="flex flex-col gap-1.5">
      {message.text === "" ? null : (
        <p className="whitespace-pre-wrap text-body text-ink">
          {splitCitations(message.text).map((part, position) => {
            switch (part.kind) {
              case "text":
                // biome-ignore lint/suspicious/noArrayIndexKey: parts of one text never reorder
                return <span key={position}>{part.text}</span>;
              case "citation":
                return (
                  <CitationChip
                    // biome-ignore lint/suspicious/noArrayIndexKey: parts of one text never reorder
                    key={position}
                    meetingId={part.meetingId}
                    seq={part.seq}
                    chipNumber={part.chipNumber}
                  />
                );
            }
          })}
        </p>
      )}
      {message.tools.map((tool, position) => (
        // biome-ignore lint/suspicious/noArrayIndexKey: one tool can run twice at once
        <p key={position} className="text-caption text-muted motion-safe:animate-pulse">
          {toolActivity[tool] ?? "Working…"}
        </p>
      ))}
    </div>
  );
}

function Message({ message }: { readonly message: ChatMessage }): ReactNode {
  switch (message.role) {
    case "owner":
      return (
        <p className="max-w-[85%] self-end rounded-lg bg-accent-soft px-3 py-2 whitespace-pre-wrap text-body text-ink">
          {message.text}
        </p>
      );
    case "assistant":
      return <Answer message={message} />;
  }
}

function TurnStatus({
  turn,
  answer,
}: {
  readonly turn: ChatTurn;
  readonly answer: ChatMessage | undefined;
}): ReactNode {
  switch (turn.status) {
    case "idle":
      return null;
    case "running":
      // Text or a tool line already shows progress.
      return answer === undefined || answer.text !== "" || answer.tools.length > 0 ? null : (
        <p className="text-caption text-muted motion-safe:animate-pulse">Thinking…</p>
      );
    case "cancelling":
      return <p className="text-caption text-muted">Stopping…</p>;
    case "failed":
      return (
        <p role="alert" className="text-caption text-danger">
          {turn.message}
        </p>
      );
  }
}

/** The questions and answers. The view stays at the end while an answer streams. */
export function ConversationView({
  conversation,
}: {
  readonly conversation: Conversation;
}): ReactNode {
  const scrollerRef = useRef<HTMLDivElement>(null);
  const distanceFromEndPxRef = useRef(0);

  // biome-ignore lint/correctness/useExhaustiveDependencies: runs when the conversation grows
  useEffect(() => {
    const scroller = scrollerRef.current;
    // The owner scrolled up to read, so new text must not pull the view away.
    if (scroller === null || distanceFromEndPxRef.current > stickToEndPx) return;
    scroller.scrollTop = scroller.scrollHeight;
  }, [conversation]);

  return (
    <div
      ref={scrollerRef}
      onScroll={(event) => {
        const scroller = event.currentTarget;
        distanceFromEndPxRef.current =
          scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight;
      }}
      className="min-h-0 flex-1 overflow-y-auto px-4 py-3"
    >
      {conversation.messages.length === 0 ? (
        <Empty title="Ask about your meetings" icon={<IconMessageCircle aria-hidden />}>
          Answers come from your meetings. Each numbered source opens the meeting at the line it
          cites.
        </Empty>
      ) : (
        <div className="flex flex-col gap-3" aria-live="polite">
          {conversation.messages.map((message, position) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: messages are only appended
            <Message key={position} message={message} />
          ))}
          <TurnStatus turn={conversation.turn} answer={conversation.messages.at(-1)} />
        </div>
      )}
    </div>
  );
}
