import { Empty } from "@lifefs/ui";
import { IconMessageCircle } from "@tabler/icons-react";
import { type ReactNode, useEffect, useRef } from "react";
import { CitationChip } from "./citation-chip";
import { splitCitations } from "./citations";
import type { AssistantMessage, ChatMessage, ChatTurn, Conversation } from "./turn";

/** Within this distance of the end, new text keeps the view at the end. */
const stickToEndPx = 48;

/** What a tool does, as the line shown while it runs and the name used when it fails. */
const toolWords: Readonly<Record<string, { readonly running: string; readonly name: string }>> = {
  search_meetings: { running: "Searching meetings…", name: "The meeting search" },
  list_meetings: { running: "Listing meetings…", name: "The meeting list" },
  get_meeting: { running: "Reading a meeting…", name: "Reading a meeting" },
  get_transcript: { running: "Reading a transcript…", name: "Reading a transcript" },
  get_note: { running: "Reading a note…", name: "Reading a note" },
  edit_note: { running: "Editing a note…", name: "The note edit" },
  stop_recording: { running: "Stopping the recording…", name: "Stopping the recording" },
};

function toolRunning(tool: string): string {
  return toolWords[tool]?.running ?? "Working…";
}

function toolName(tool: string): string {
  return toolWords[tool]?.name ?? "A tool";
}

function AnswerText({ message }: { readonly message: AssistantMessage }): ReactNode {
  if (message.text === "") return null;
  const listed = message.end.kind === "complete" ? message.end.citations : null;
  return (
    <p className="whitespace-pre-wrap text-body text-ink">
      {splitCitations(message.text, listed).map((part) => {
        switch (part.kind) {
          case "text":
            return <span key={part.start}>{part.text}</span>;
          case "citation":
            return (
              <CitationChip
                key={part.start}
                meetingId={part.meetingId}
                seq={part.seq}
                chipNumber={part.chipNumber}
              />
            );
        }
      })}
    </p>
  );
}

/** The quiet facts under an answer: failed tools, dropped sources, a stop. */
function AnswerNotes({ message }: { readonly message: AssistantMessage }): ReactNode {
  const dropped = message.end.kind === "complete" ? message.end.droppedCitationCount : 0;
  return (
    <>
      {/* One tool can fail twice, so its name is not a key; the list only grows. */}
      {message.failedTools.map((tool, position) => (
        <p key={position} className="text-caption text-warning">
          {toolName(tool)} failed, so the answer may miss what it would have found.
        </p>
      ))}
      {dropped === 0 ? null : (
        <p className="text-caption text-muted">
          {dropped === 1
            ? "1 source was removed: no stored transcript line matches it."
            : `${String(dropped)} sources were removed: no stored transcript line matches them.`}
        </p>
      )}
      {message.end.kind === "stopped" ? <p className="text-caption text-muted">Stopped.</p> : null}
    </>
  );
}

function Answer({ message }: { readonly message: AssistantMessage }): ReactNode {
  return (
    <div className="flex flex-col gap-1.5">
      <AnswerText message={message} />
      {/* One tool can run twice at once, so its name is not a key. */}
      {message.runningTools.map((tool, position) => (
        <p key={position} className="text-caption text-muted motion-safe:animate-pulse">
          {toolRunning(tool)}
        </p>
      ))}
      <AnswerNotes message={message} />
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
      return answer?.role !== "assistant" ||
        answer.text !== "" ||
        answer.runningTools.length > 0 ? null : (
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

  // The conversation is the trigger: each new part of an answer may need the view moved.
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
        // Busy while an answer streams, so a screen reader reads it once, not per fragment.
        <div
          className="flex flex-col gap-3"
          aria-live="polite"
          aria-busy={conversation.turn.status === "running"}
        >
          {/* Messages are only appended, and a cleared chat drops them all, so a position names one message. */}
          {conversation.messages.map((message, position) => (
            <Message key={position} message={message} />
          ))}
          <TurnStatus turn={conversation.turn} answer={conversation.messages.at(-1)} />
        </div>
      )}
    </div>
  );
}
