# Telemetry

Goal: diagnose a desktop bug from one occurrence, without reproducing it. The design ports
meeting-capture's telemetry crate and adds crash capture, upload, a privacy registry and a call
journey check.

## How others do it

| Product | Pattern lifefs takes |
|---|---|
| Zed | A crash monitor sidecar per process (Embark `crash-handler` + `minidumper`), panic hook, opt-in upload |
| Electron and Chrome | Crashpad-style out-of-process dumps, crash annotations kept current with app state |
| VS Code | Telemetry levels (`off`, `crash`, `error`, `all`), a page that lists every field sent |
| Sentry | Breadcrumb ring, release health as crash-free sessions per version |
| meeting-capture | OTel-shaped JSON lines, trace ids hashed from `call.id`, flight recorder, detectors with a failing-layer verdict, offline replay, fault injection |
| mrec | fsynced panic line, `0600` log files, 16 KB line cap |

## Choices

| Category | Pick | Ruled out |
|---|---|---|
| Instrumentation | `tracing` with the ported JSON-lines layer in every Rust process. Webview and extension send typed events to Rust. Swift reports through a callback into Rust | OTel SDK on devices: Rust traces are beta, and its in-memory queue loses data offline |
| Crashes | `crash-handler` + `minidumper` sidecar per process, panic hook, macOS `.ips` reports as fallback | Sentry native SDK: ships memory dumps off the device |
| Device storage | Daily JSONL files, 14 days, `debug/` 1 GB, 16 KB lines. Upload cursor in the outbox SQLite | SQLite for logs: harder to tail and replay |
| Transport | Device tails its files and posts OTLP to `lifefs-server` `/telemetry/v1/*` with its device token. The server checks the field allow-list and forwards to a Collector with a disk queue | Direct device-to-backend: no auth or allow-list check in our hands |
| Backend | None until phase 2 ends: local files, bundles and `lifefs debug`. Then a personal ClickStack (HyperDX on ClickHouse) on `afk-agents` is the first candidate; OpenObserve if the host has under 8 GB | The work ClickStack: personal data under employer admin access. Sentry self-hosted: 16 GB RAM. rrweb session replay: the UI renders transcripts and mail |

## Privacy rules

- Every log field is in a closed registry in the `telemetry` crate. Each key has a class: `Id`,
  `Code`, `Count`, `DurationMs`, `Bytes`, `Version`, `Timestamp`, `Measure`, `PathRedacted`, `Text`.
- A key not in the registry is dropped and counted. Debug builds fail on it.
- `Text` values go only to a local `debug/<scope>/text.jsonl`. They are never uploaded, never in the
  flight recorder, and never in daily logs.
- `device.uid` is a `Text` key and stays local-only (decision 63).
- No titles, names, emails or channel names in shipped records. They become hashed ids.
- `jobs.last_error` is stored error text, held to the same rule. A note fault stores a closed
  kind (`note_edited`, `read_note`, ...) and the I/O error kind, never the note path, which
  carries the meeting title, or text quoted from the note. Older rows may still hold content, so
  no bundle or upload carries `last_error`.
- `gen_ai.*` spans carry model, token counts, duration and schema id, never prompts or replies.
- Minidumps never leave the device. Only module-plus-offset frames are uploaded.
- Consent at first run: `off`, `crash`, `error` or `all`.
- The Collector's `allowed_keys`, the TypeScript event union and the extension Zod schema are
  generated from the registry. `just check` fails on a diff. `allowed_keys` leaves out every `Text`
  key, so no `Text` key, `device.uid` included, reaches the backend.

## Correlation

| Id | Made by | Carried to |
|---|---|---|
| `call.id` | Desktop at `Call::Detected` (ULID) | Helper, extension, the call observation, its job |
| Call trace | First 16 bytes of SHA-256(`call.id`) | Every process derives it; no header needed |
| `meet.session.id` | Extension per Meet tab | Desktop maps it to `call.id` once |
| `observation.id` | Outbox entry | `PUT /observations` sends W3C `traceparent` |
| `job.id`, `job.attempt` | Server | Attempt trace with a span link to the call trace |
| `meeting.id` | Pipeline | Note frontmatter, so a note maps back to its trace |
| `device.id`, `service.instance.id` | Enrolment, process start | Resource attributes on every line |

## Flight recorder and bundles

- Each Rust process keeps 10 min or 8 MB of DEBUG lines in memory. The webview and the extension
  keep 500-entry rings.
- A detector raise, a helper exit, a pipeline failure, a panic, a UI error or "Save debug report"
  makes every process in the call's trace dump its recorder locally.
- Dump reasons include `call_problem` (a raised or changed problem) and `helper_failed`. A call
  dumps at most once per problem code per 60 s.
- Dump folders: 14 days, 1 GB in all, the oldest evicted first, never one written in the last day.
  The process that owns the folder prunes it: the desktop app at start, when a call with a problem
  ends and hourly; the server at start and after each failed job.
- Diagnostic bundles have four scopes: call, meeting, note, last 30 minutes. A bundle holds the
  logs, recorder dumps, server lines for its traces, the job transitions and outbox entries.
  Text is added only when the user ticks "include text".

## Detectors

- Port meeting-capture's `detectors` and `capture-check` (fault injection) unchanged.
- The desktop runs the detectors live. The telemetry tap copies each detector line into a bounded
  channel of 2048 lines; a full channel drops the line and counts it in
  `telemetry.dropped.tap_lines`. A 1 s tick feeds the host and logs `host.suspended` after a wake.
  The tap also carries the native host's detector lines: a thread holds `native-host-<date>.jsonl`
  open and reads it from the end of the current UTC day's file, every 1 s while a call is live on
  the Mac (`MacCalls`) and every 5 s otherwise; a call that opens wakes it at once.
- The desktop's host metrics thread writes a daily row every 10 s while a call is live on the Mac
  and every 60 s otherwise, and a call that opens or ends moves the next row at once. It samples the
  app and the helpers in the capture supervisor's `HostGauges` book, which also holds the recording
  calls whose `metrics.jsonl` takes each sample. The supervisor owns the book; each entry lives as
  long as its helper or call. It offers each new line whose `event.name` a byte search finds wanted,
  and the tap holds lines encoded. Lines written before the app started are not replayed.
- Add layers: `native_host`, `outbox`, `server_ingest`, `pipeline`, `projector`, `ui`.
- The server runs a call journey check for each ended call. A stage past its deadline raises
  `meeting_note_missing` with the last stage reached.

| Stage | Evidence | Deadline after call end |
|---|---|---|
| `captured` | caption count or audio segments | 0 |
| `observed` | outbox entry `Sent` | 2 min online |
| `ingested` | observation row | 2 min |
| `job_succeeded` | `job_transitions` | 10 min |
| `note_written` | projector event with `meeting.id` | 1 min after the job |

- `lifefs doctor` checks permissions, extension link, server reach, clock skew, disk, upload lag
  and waiting crash dumps.
- `lifefs debug journey <call.id>` prints each stage with its time in the server's `time_zone`,
  labelled with its offset, such as `UTC+05:30`.

## Build order

| Phase | Work |
|---|---|
| 0 | Field registry type, unknown-key `debug_assert`, telemetry lint script in `just check` |
| 1 | Port the `telemetry` crate with the registry, server spans for HTTP and jobs, panic hook, `lifefs debug timeline`, `journey`. `debug replay` and `debug timeline --by-minute` come with the detectors in phase 3 |
| 2 | Webview events, error boundaries, UI heartbeat, crash sidecars, consent setting, bundle v1. Upload, relay and a backend wait for the decision after phase 2 |
| 3 | Extension ring, native host logs, caption detectors, journey check, note bundle |
| 4 | Helper recorder and crash sidecar, `.ips` collection, `capture-check` with its 13 inject cases |
| Later | STT fallback reasons, source pull lag, `gen_ai.*` spans, relay rate limits, MetricKit on iOS, WER on Windows |

The canary-string check (a marker string in fixture content must never reach logs, dumps, bundles
or uploads) lands with the hardening phase tests.

## Open decisions

- Backend after phase 2: ClickStack on `afk-agents`, or Honeycomb free tier to skip running it.
- Whether a `.dmp` may ever leave the device. Default: never.
- Journey deadlines get tuned from phase 3 data.
