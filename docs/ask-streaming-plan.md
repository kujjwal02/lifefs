# Plan: Ask streams tokens

Scheduled on the roadmap under later ports. The owner chose option B (no schema for Ask) and a
session that lives across the moves of one turn only, so the pool limits question is closed.


## What runs now

- `ask/turn.rs`: each move is one `AgentRunner::run_typed::<AgentReply>` call. It spawns a new
  `claude -p` process, sends the system prompt and the whole `history(steps)` envelope (up to
  256 KiB), and reads one `result` event.
- `--json-schema` makes the reply a `StructuredOutput` tool input, so the answer text sits inside
  JSON. `send_answer` checks citations, then sends one `delta` per paragraph.

## Part A: stream tokens

1. Add `--include-partial-messages`. Claude Code then emits `stream_event` lines with
   `content_block_delta`. Under `--json-schema` these are `input_json_delta` fragments of the
   reply object, not text.
2. Two ways to get answer text out:
   - A. Keep the schema. Feed fragments to an incremental JSON reader and emit the `answer`
     string as it grows. Library candidates: `jiter` (partial mode parses a prefix, not a
     stream: O(n^2) re-parse per fragment), `struson` (streaming reader, blocks on a pull API).
     A hand-written string scanner for one known key is about 80 lines.
   - B. Drop the schema for Ask. The model replies with either one JSON tool-call line or
     Markdown. The first non-space byte decides (`{` means a tool call). Text deltas stream as
     they come. The repair turn covers a malformed tool-call line.
   Recommendation: B. It removes the JSON-in-JSON escaping and needs no partial parser.
3. Citations: a `delta` promises checked marks. A streamer holds back text from `[meeting:` until
   the mark closes or passes 64 bytes, checks it, then emits it or drops it. The check runs per
   mark, so row 59's batch method helps here only at the end. The `message_end` list stays the
   source of truth.
4. `AgentRunner` gains a streaming call: `run_streamed(system, message, deadline, sink)` where the
   sink is an `mpsc::Sender<TextDelta>`. The `Session` loop forwards `stream_event` text deltas
   before the `result` event.

## Part B: one runner session per chat

1. `AskService` holds a pool `ChatId -> RunnerSession`. A session is one live `claude -p`
   process with `--input-format stream-json`. A move sends only the steps added since the last
   move, not the whole history.
2. Lifecycle (one enum, pure `step`, per the project rule):
   `Idle { last_used }`, `Busy`, `Broken`. Events: `MoveStarted`, `MoveEnded`, `ProcessDied`,
   `IdleExpired`. A `Broken` or missing session is opened fresh with the full `history` envelope.
3. Limits to decide: idle timeout (proposal 10 min), most live sessions (proposal 2, the turn
   cap), the per-move deadline (today `Session` has one deadline from open; it must become per
   exchange).
4. Context growth: a long chat passes the model's context. Today `history` trims to 256 KiB per
   move. A live session cannot trim; the pool must close the session once its sent bytes pass the
   budget, and reopen with a trimmed history.
5. A settings change of `llm.model` closes every pooled session.

## Decisions needed

1. Part A option A or B (reply format for Ask).
2. Pool limits: idle timeout and most live sessions. The memory of one idle `claude` process is
   not measured yet; measure it before this decision.
3. Whether a session may live across turns, or only across the moves of one turn. Across moves
   only removes the idle timer and the model-change rule, and keeps most of the token saving.

## Size

Part A: about a day with option B, including the citation hold-back. Part B: one to two days with
the lifecycle, the pool and the live tests. Files: `crates/agents/src/claude_code/`,
`crates/agents/src/lib.rs`, `crates/server/src/ask/{turn,answer,mod}.rs`. No migration.
