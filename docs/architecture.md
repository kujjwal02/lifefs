# Architecture

lifefs stores context from work and personal life, and later acts on it. It has one server and
several clients. The server owns the data. Clients capture, upload and display it.

## Processes

| Process | Stack | Job |
|---|---|---|
| `lifefs-server` | Rust, axum, sqlx, Postgres 17 with pgvector | API, observation store, cloud sources, pipelines, agent runs, markdown projection. On the Mac, the desktop app runs it as a child process with its own Postgres |
| `lifefs-desktop` | Tauri 2, React 19, TypeScript, Motion | Main window and menu bar menu, device sources, capture supervision, upload outbox |
| `lifefs-capture` | Rust helper binary (Swift where an Apple API needs it) | Owns audio and video devices. A crash never takes down the desktop app |
| `lifefs` CLI | Rust, clap | Reprocess, ingest, inspect jobs and replay logs without the UI |
| Chrome extension | MV3, TypeScript, React popup | Meet captions, chat and roster, tab video; talks to the desktop app by native messaging |
| iOS app (later) | SwiftUI, client generated from OpenAPI | Voice notes, share sheet capture, read and search |

On the Mac, the desktop app starts `lifefs-server` at launch and stops it at quit (decision 105).
The server starts its own Postgres 17 with pgvector, built into the server binary, and stops it
when it stops. `LIFEFS_SERVER_URL` names a server the app does not run, such as the live server
or a tunnel. The same binary deploys to a VPS later, with an external Postgres. Auth is on from
day one, including on localhost.

## Data model

Three layers. Each layer can be rebuilt from the one below it.

1. Observations. An immutable fact from one source: an email, a Slack message, a caption line, a
   call, a calendar event. Keyed by `(source_id, external_id)` with a content hash. Re-ingest is a
   no-op. Raw payloads are kept, so a parser fix can reprocess history.
   One exception (decision 58): forgetting a person's voice removes that person's voice vectors
   from stored `Diarization` lines. `voice_redaction::redact_voice_vectors` is the only writer; it
   keeps the line and its speaker turns and records each erasure in `observation_voice_redactions`.
2. Derived records. Meetings, transcripts, threads, people, organisations, projects, commitments,
   embeddings. Each row records the observation ids and the pipeline version that made it.
3. Projections. Markdown notes in `~/knowledge`, search indexes, digests. Written by projectors.
   A user edit in a note is kept by section markers and per-section hashes, as in meeting-capture.

Media (WAV, MP4) is not an observation body. It lives on the capturing device or in the archive
store, and an observation links it by id.

## Crates

```text
crates/
  core/            domain types, ids, closed enums, step functions. No IO.
  store/           Postgres access with sqlx, migrations, the jobs table
  embedded-postgres/ the desktop app's own Postgres 17 with pgvector, started by the server
  source-sdk/      the Source trait, Observation builder, cursor and backoff types
  google-oauth/    the Google OAuth client, scopes, PKCE loopback sign-in and revoke; not a source
  sources/
    gmail/         Gmail API, history id cursor
    outlook/       Microsoft Graph mail and calendar, delta links
    slack/         Slack Web API messages, user token
    google-calendar/
    meet/          parser for the extension's call logs
    slack-huddle/  macOS accessibility reader for huddle captions
    call-audio/    mic-holder detection and capture control
  pipelines/
    meetings/      transcript merge, STT fallback, calendar match, extraction, citation check
  stt/             SpeechToText trait: Deepgram, local Parakeet
  agents/          AgentRunner trait: claude-code, codex, pi
  settings/        typed server settings, settings commands, secrets sealed with a key file
  import-mc/       reads a meeting-capture backup read-only into keyed records
  store-import-mc/ the ImportSink over Postgres for import-mc; deleted after cutover
  projector/       markdown writer for ~/knowledge
  backup/          Postgres dump to a file, verified by a restore into a scratch database
  server/          axum routes, auth, OpenAPI, scheduler
  server-config/   the server config file, read by the server and written by the desktop app
  capture/         lifefs-capture helper
  cli/             the lifefs command; `debug replay` runs lifefs-detectors over a saved bundle; `ingest`, `sweep`, `archive`, `restore`, `extract` and `drive` run one pipeline or Drive step by hand
  accessibility/   macOS accessibility adapter: every unsafe AX call, trust, reads, presses
  telemetry/       field registry, JSON lines, flight recorder, crash sidecar, upload
  detectors/       problem rules per layer, failing-layer verdict, replay
  actions/         (phase A1) proposals, policy, executors
tools/
  ax/              lifefs-ax: presses, reads and waits for app controls in live passes
  e2e/             bun drivers for live passes on the Mac, such as just live-slack
  port/            crate import script, rename codemod
  oracle/          its own Cargo workspace: unchanged mc code as legacy crates beside lifefs,
                   so each stage diffs both engines on mc's recorded calls
apps/
  desktop/         Tauri app: React windows (src), Rust shell and menu bar menu (src-tauri)
  extension/       Chrome extension
  docs-site/       Fumadocs site on React Router, diagrams from the LikeC4 model
packages/
  api-client/      TypeScript client generated from openapi.json
  ui/              design tokens, Motion presets, shared components
```

Dependency direction: `core` -> `store`, `source-sdk` -> `sources/*`, `pipelines/*`, `agents`,
`actions` -> `server`, `desktop`, `cli`. `just arch-check` fails on an edge that points the other
way.

## How a source plugs in

A source is one crate that implements one trait. It never imports another source.

```rust
pub trait Source: Send + Sync {
    const KIND: SourceKind; // closed enum in core
    type Cursor: Serialize + DeserializeOwned + Send + Sync;

    fn pull(&self, cursor: Option<Self::Cursor>, sink: &mut ObservationSink)
        -> impl Future<Output = Result<PullOutcome<Self::Cursor>, SourceError>> + Send;
}
```

The trait lives in `crates/source-sdk`. A source holds its own config and credentials, given by
the code that builds it. The runner (`pull_once`) writes under `KIND`, stores the cursor and steps
the connection state, so a source never touches the store.

Where a source runs is a property of the source, not of the code that calls it:

- Cloud sources (Gmail, Outlook, Slack messages, calendars) run in the server scheduler.
- Device sources (call capture, Meet extension, Slack huddle captions) run in the desktop app. The
  desktop writes observations to a local SQLite outbox. The outbox uploads them to the server with
  idempotent `PUT /observations/{source}/{external_id}`.

Adding a source means: one crate, one `SourceKind` variant, one registry line, one LikeC4 element.

## Explicit state

Every lifecycle is an enum with a pure `step` function. The jobs table stores the state in one
column with its transitions in `job_transitions`. Lifecycles known now:

| Lifecycle | States |
|---|---|
| Job | `Queued`, `Leased`, `WaitingRetry`, `Succeeded`, `Failed`, `Cancelled` |
| Call | `Detected`, `Recording`, `Paused`, `Ended` |
| Call session (one Meet tab or huddle window of a call) | `Attached`, `Ended` |
| Call media (the files of one call, decision 93) | `Stems`, `Finalizing`, `Finalized`, `FinalizeFailed`, `Archived`, `PurgeDue`, `PurgeKept`, `Purged`, `EraseDue`, `Erased` |
| Outbox entry | `Pending`, `Sending`, `Sent`, `Rejected` |
| Source connection | `NeedsAuth`, `Healthy`, `Degraded`, `Paused` |
| Source pause (Meet, Slack huddles, on the Mac) | `Recording`, `Paused`, each with its kept earlier spans |
| Own server (the desktop app's `lifefs-server`) | `Due`, `Starting`, `Ready`, `Unresponsive`, `Restarting`, `Failed`, `Stopping`, `Stopped` |
| Embedded Postgres | `ClaimingFolder`, `SettingUp`, `CheckingLock`, `ClearingStaleLock`, `StoppingLeftover` (`Fast`, then `Immediate`), `AddingPgvector`, `Starting`, `CreatingDatabase`, `Running`, `Stopping`, `Stopped` |
| Action (phase A1) | `Proposed`, `Approved`, `Running`, `Succeeded`, `Failed`, `Cancelled` |

meeting-capture derived job state from six columns and spread the call folder lifecycle over about
ten files. lifefs stores both as one state column each.

## Agents

All model work goes through `AgentRunner`. Runners wrap the CLIs of existing subscriptions:
`claude -p --output-format stream-json --json-schema`, `codex exec --output-schema`,
`pi --mode rpc`. An API runner (Anthropic, OpenAI-compatible) exists for machines without a
signed-in CLI. A runner returns typed output checked against a JSON schema generated by schemars.
Agents read lifefs data through one MCP server on `lifefs-server`.

## Telemetry

See [telemetry.md](telemetry.md).

## Actions (roadmap phases A1 to A3)

The foundation work that keeps actions cheap later:

- Every derived record links its observations, so a proposal can cite why it exists.
- People and threads have stable ids across sources, so "reply to Priya" resolves to one thread.
- `AgentRunner` already returns typed output, so a proposal is one more output type.
- The `actions` crate boundary is reserved. Executors depend on sources for credentials, never the
  other way round.
