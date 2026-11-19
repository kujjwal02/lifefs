# Review guidelines

Every change passes these checks before merge. The `lifefs-review` skill in `.claude/skills/` runs
them. A finding names the rule, the file and line, and the fix.

Severity:

- High: loses or corrupts data, leaks a secret or private content, breaks a module boundary, or adds
  hidden state.
- Medium: makes a bug harder to find, adds a second way to do one job, or misses a check below.
- Low: naming, wording, small simplifications.

## 1. State is explicit

- Model each lifecycle as one enum, with the data each state needs inside its variant. Never model
  it as a set of booleans or nullable fields (`is_recording`, `paused_at`, `error`).
- Declare the legal transitions as a table beside `step`. `step` rejects any other transition.
- Write each transition as a pure function:
  `fn step(state, event) -> Result<(State, Vec<Effect>), TransitionError>`. Run the effects in the
  shell, never inside `step`.
- An illegal transition returns an error that names the state and the event. It never falls through.
- Store a persisted state in one `state` column of a closed type, with a CHECK constraint or a
  Postgres enum. Write every transition to a `*_transitions` table with time, from, to and cause.
- Match on state enums with no wildcard arm. A new state must fail compilation where it is not
  handled.
- Frontend: model screen and request state as a discriminated union (`{ kind: "loading" } | { kind:
  "ready"; ... }`). Never pair `isLoading` with `error` and `data`.
- Reject module-level mutable state, singletons and caches without an owner, a size cap and an
  eviction rule.

## 2. Modules stay separate

- The dependency direction is `core` -> `store` -> `sources/*`, `agents/*`, `actions/*` -> `server`
  -> apps. Reject an import that points the other way.
- A source crate depends only on `core` and `source-sdk`. It never imports another source.
- A new source adds one crate and one registry line. If it edits `core`, `store` or the server
  routes, the change needs a reason in the PR.
- Cross-process contracts live in one place: Rust types in `core`, exported to TypeScript by
  codegen. Reject hand-written duplicate types in TypeScript.
- A module's public surface is small. Reject `pub` items that no other crate uses.
- Section 17 covers module depth.

## 3. Data is append-only and traceable

- Sources write observations. An observation is immutable and has a source, an external id, a
  capture time in UTC and a content hash. Re-ingesting the same item is a no-op.
- Derived tables (people, threads, meetings, summaries, embeddings) can be rebuilt from
  observations. A change that makes a derived table the only copy of a fact is High.
- Every derived row records the observation ids and the pipeline version that produced it.
- Schema changes are forward migrations in `store/migrations`. Never edit an applied migration.
- Raw media stays on the capturing device or in the archive store. It never goes into the
  repo or the markdown vault.

## 4. Errors are loud and specific

- No `unwrap`, `expect` or `panic!` outside `main` setup. No `let _ =` on a `Result`.
- Each crate has one `thiserror` error enum. The server maps it to an HTTP status in one place.
- An error message names the input that failed and the valid options.
- A retried job records each attempt, its error and its next run time. A job never retries forever.
- A degraded source shows in the UI and in `/health`. It never fails silently.

## 5. Types close the input space

- A value compared in more than one place is an enum. Validate it once at the boundary.
- IDs are newtypes (`ObservationId`, `SourceId`). Never pass a bare `String` or `Uuid` across a
  module boundary.
- Units go in names: `timeout_ms`, `duration_s`, `size_bytes`.
- Times are stored as UTC `timestamptz`. Convert to the user's zone only at display.

## 6. Every run can be traced

- Every request, job and source poll opens a `tracing` span with a correlation id.
- Field names follow OpenTelemetry semantic conventions.
- Logs never contain message bodies, transcripts, tokens or email addresses. Log ids and counts.
- Every log field is in the telemetry registry. A new field needs a class; `Text` stays local.
- A new failure mode adds a detector or a journey stage, so it shows without a repro.
- A job's state, attempts and last error show in the desktop app without reading logs.

## 7. Actions are gated (from phase A1)

- An action starts as a proposal. Its lifecycle is the explicit enum `Proposed -> Approved ->
  Running -> Succeeded | Failed | Cancelled`.
- An action declares its capability (`send_email`, `post_slack`) and its scope. The policy table
  decides whether it needs approval.
- Every action has a dry run that shows the exact payload. Every run writes an audit row.
- An autonomous action needs an explicit policy row. Reject code that skips the policy check.

## 8. Agent runners are replaceable

- Code calls agents only through the `AgentRunner` trait. Reject a direct `claude`, `codex` or `pi`
  call outside its runner crate.
- A runner returns typed output validated against a JSON schema. A bad reply gets a bounded
  number of repair turns, then fails with the runner and model named.
- A runner gets the least tool access the task needs. Record the prompt version with each output.

## 9. Security and privacy

- No secrets, tokens, client data or personal data in commits, fixtures or logs.
- Clients keep secrets in an owner-only file until the hardening phase moves them to the OS
  keychain. The server keeps them in environment or a secrets file.
- Every server route needs auth, including on localhost. Device tokens are per device and revocable.
- OAuth scopes are the smallest that work. A new scope needs a reason in the PR.
- The Chrome extension requests only the host permissions its sources need.

## 10. Simplicity and no overengineering

Solve the cases that happen. A rare edge case does not need its own code path when the existing
code handles it gracefully and the limit is written down.

- Prefer one boring way. A new background process, queue, cache, config option or abstraction
  needs a reason in the PR.
- Build for the current phase. Code for a later phase's needs, a second backend, or a setting no
  one has asked for is a Medium finding. Remove it, and add a roadmap line if the need is real.
- A rare edge case is handled gracefully when nothing is lost or corrupted, the user or the log
  gets a clear error with the correlation id, and the system recovers on retry or restart. Such a
  case is documented, not solved: add it to "Known limits" on the feature's concept page.
- Code that solves an edge case nobody has seen, when a graceful failure would do, is a Medium
  finding. Examples: a retry or fallback for a failure never observed, a special path for an input
  the source never sends, a configurable value with one sensible default.
- Edge cases that lose recordings, observations or user edits, or that fail silently, are never
  "rare enough". They need handling (sections 3 and 4).
- Fewer lines win when behaviour is equal. Flag code a simpler construct, an existing helper or a
  library call would replace.
- Delete code a change makes unused, in the same change.
- Functions stay under 60 lines. Files stay under the caps in `docs/engineering-standards.md`.
  Split by domain job, not by type. A new size exemption is Medium unless it is generated code.
- Names state the domain job. Reject `data`, `info`, `item`, `result`, `temp`, `Helper`, `Manager`.
- Comments say why, never what.

## 11. Tests

- No automated tests until the hardening phase. Do not ask for tests in review before then.
- Green means `just check`. Never silence a lint or loosen a type to go green.
- Flag code that will be hard to test later: IO inside `step`, global state, hidden clocks.

## 12. Interface

- The design rules in `docs/design.md` apply. Run impeccable's `/audit` on any changed screen.
- Animations use the motion tokens. Every animation respects `prefers-reduced-motion`.
- Every async view has loading, empty, error and ready states, built from the discriminated union.
- Text meets WCAG AA contrast in light and dark themes. Every control works from the keyboard.

## 13. Strong types and checks

- Reject `any`, `as` casts, non-null `!` and `@ts-ignore` in hand-written TypeScript.
- Reject a hand-written type that duplicates a generated one (OpenAPI, specta, ts-rs, schemars).
- Reject raw `sqlx::query` where `query_as!` works.
- Untrusted input passes a Zod schema or a serde type with `deny_unknown_fields` at the edge.
- Reject a lint `allow` or `eslint-disable` without a reason on the same line.

## 14. Architecture docs

- A new crate, package, source, agent runner or cross-module edge updates the LikeC4 model.
- A new user-facing feature adds a flow view and a concept page.
- `just arch-check` passes. A missing model change is Medium; a model that contradicts the code is
  High.

## 15. Production readiness

- The change meets `docs/production-readiness.md` as if it shipped to the public today.
- Reject hard-coded paths, names, domains, accounts, time zones or developer-only setup steps.
- A new permission, OAuth scope or background process states its first-run prompt and its
  uninstall step.
- A new user-visible string goes in the message catalogue. A new error has a user message and a
  telemetry reference id.
- Missing onboarding, empty state, export or uninstall coverage for a new feature is Medium.

## 16. Use a library first

- The default is a maintained library. Reject hand-written code for a job a library already does:
  parsing, retries and backoff, time zones, OAuth, JSON schema, audio resampling, CLI parsing,
  date formatting, UI primitives, state charts in diagrams.
- Hand-written code needs a reason in the PR: a measured performance gap, a licence outside the
  cargo-deny list, a dependency far larger than the need, an abandoned crate, or a missing
  feature that upstream will not take.
- A port that brings hand-rolled code from mc or mrec checks for a library replacement in pass 2.
  mrec's hand-rolled MCP server and mc's hand-rolled protobuf are examples to re-check.
- Before adding a library, check: licence (cargo-deny or the npm licence list), last release
  within 12 months, download count, open security advisories, and size. Prefer one library per
  job across the workspace.
- Wrap a library only where lifefs needs a second implementation or a domain type. Do not wrap it
  to rename its calls.

## 17. Deep modules

Use the `codebase-design` skill vocabulary: module, interface, depth, adapter, leverage, locality.

- A module hides a lot behind a small interface. Reject a shallow module whose interface is about
  as large as its implementation, or whose callers must call its functions in a set order.
- Deletion test: deleting a module should spread its complexity into many callers. If deleting it
  only moves code, it is a pass-through. Merge it into its caller.
- Things that change together live together. A feature split across crates by layer (types here,
  store there, handler elsewhere) with no reason is Medium.
- Few links between modules. Reject a new import between two modules at the same level (two
  sources, two pipelines) and any import of a more volatile module by a stable one.
- An interface with one adapter is a guess. Add the trait when the second adapter arrives, unless
  the first is a fake for the dev inspector or the mock engine.
- Callers depend on the interface, never on an implementation detail: no reaching into another
  crate's tables, files or internal types.
- Special cases are findings: an `if` for one value, a parameter for one caller, a swallowed
  error, a sleep. Each one points at a requirement the module does not model yet.
- `just arch-check` prints the crate import graph. Review reads it for new edges.

## 18. Fix the cause, not the symptom

A fix may take more code now. It must leave the modules as deep and separate as before.

- Fix the bug in the module that owns the cause, through that module's interface. A change in a
  caller that hides the cause is a hack.
- These are High: a retry, sleep, timeout or limit raised with no stated cause; an `if` for one
  value or one caller; a flag that skips a check; a copy of logic in a second module; a debug-only
  path the real path then relies on; a test seam that widens a public interface.
- The commit message of a bug fix states the root cause: what broke, why, and why the fix sits in
  that module.
- When the proper fix is larger, do the larger fix. When it must wait, record a decision or a
  roadmap item and leave the failure visible. Never cover it.
- A fix does not widen an interface for one caller, add a link between modules or move logic out
  of the module that owns it. When the right fix needs a new interface, design it first with the
  `codebase-design` skill.
