# Port speed: a 2-hour runbook per feature

Scope: port meeting-capture (mc) and mrec features into lifefs in two passes. Pass 1 brings code
in until it builds. Pass 2 applies lifefs rules. No automated tests until the hardening phase.
Checks are `cargo check`, clippy, the file-size cap, codegen diffs and one manual run on real
data. The bulk parity oracle is a cutover check tool, not a test suite.

The trial ran on 2026-11-18 in a throwaway workspace. Its import script and rename codemod are in
`tools/port/`.

## Verdict

- Pass 1 is close to free. 14 crates (36.7k lines) went green in about 4 minutes of wall clock.
- The 2 hours go to pass 2 work that the trial cannot shrink: state rewrites, the SQLite to
  Postgres move, Tauri wiring, codegen, and the manual run on real data.
- A 2-hour slot fits about 70% of features. Capture, the Meet extension and the Tauri app monolith
  need 2 to 5 slots each.
- Revised total for mc: about 60 slots of 2 hours, or 40 evenings, against 109. Part of that drop
  comes from deferring tests. Budget 15 to 20 evenings for the hardening phase.

## Trial results

Clock: `date +%T` before and after each step, in IST. Machine: M-series Mac, 8 cores, 16 GB.
All builds ran `--offline` from the local cargo cache. Times include agent think time.

| Step | Kind | Lines | Wall clock | Result |
|---|---|---|---|---|
| Workspace setup (root manifest, lifefs lints, clippy.toml, lock copy) | setup | | ~40 s | green |
| `stt` pass 1 | pure Rust, HTTP | 2,026 | 25 s (first build 11.6 s) | green |
| `jobs` pass 1 | SQLite state | 2,025 | 7 s | green |
| `native-host` pass 1 with an ast-grep rename codemod | process boundary | 596 | 24 s | green, 3 strings renamed |
| `sources` + `huddle-captions` pass 1, import script written | parsers + macOS AX FFI | 4,120 | 35 s | green |
| `pipeline` and its closure (7 more crates, cidre FFI) | large, Tauri-adjacent | 30,700 | 34 s (first build 23.7 s) | green |
| mrec `proto` + `detect` pass 1 | mrec, CoreAudio FFI | 4,237 | 1 min | blocked: `ts-rs` 12 is not in the local cache and the trial was offline |
| `jobs` pass 2 sketch: `Job` enum, pure `step`, retry delays as data, legacy row mapping | rewrite | 339 new | 85 s | clippy clean under lifefs deny lints |
| `stt` pass 2: 5 clippy findings fixed, Wispr (F17) removed from `stt` and `pipeline` | lift | | 72 s | clippy clean, workspace green |
| Split `sources/browser_call.rs` 613 into 395 + 228 | mechanical split | 613 | 19 s | workspace green, public API unchanged |

Total hands-on time: 14:32:38 to 14:41:04 IST, about 8.5 minutes.

Debt the pass-1 import carries (13 mc crates, `cargo clippy -- --cap-lints warn`):

```text
179 findings: 49 too_many_lines (>60), 25 indexing, 22 slicing, 19 let_underscore_must_use,
41 doc backticks, 18 unwrap/expect, 5 wildcard enum match
27 files over 400 lines (pipeline 10, telemetry 3, video-capture 3, stem-writer 3, call-finalize 3)
24 `unsafe ` sites (FFI crates)
cargo shear: 7 unused workspace deps after the Wispr removal, found in 0.35 s
```

Live data, read-only (`sqlite3 -readonly`, counts only): `jobs.sqlite` holds 141 meetings in 5
column combinations. 130 are written with notes. 11 failed extraction for good. Inputs: 85
browser-call logs, 44 huddle logs, 74 call folders. Notes: 138 `.md` files under
`~/knowledge/areas/meetings/`.

### Frictions found

1. Optional deps inherited from the workspace (`stt` `wispr` feature) stop the manifest from
   loading. The import script copies every inherited dep, optional ones included.
2. Crates pull siblings. `call-finalize` needs `capture-protocol`, found only on the next
   `cargo check`. Import the closure from `cargo metadata` in one step.
3. Sibling renames cost nothing with an alias:
   `sources = { package = "lifefs-sources", path = "crates/sources" }` keeps `use sources::`
   compiling. Rename the paths in pass 2.
4. The first import script used regex on TOML. It grabbed `[package]` keys and ran over
   multi-line entries. Parse with `tomllib` (fixed in `tools/port/import_crate.py`).
5. `huddle-captions` has its own `[lints]` table, so the lifefs lints skipped it. Pass 1 sets
   `[lints] workspace = true`; FFI crates allow `unsafe_code` in the FFI module only.
6. The two repos declare the same dep with different features (`uuid`: mc `v4`; mrec
   `serde, v4, v7`). The root manifest must hold the union, or mrec code fails on `now_v7`.
7. mrec needs crates absent from the local cache (`ts-rs` 12). Run one `cargo fetch` with network
   before fan-out.
8. ast-grep `transform` needs a named metavariable. The first rule panicked with "transform var
   must be named". `kind: string_content` plus `pattern: $S` works.
9. Dropping a feature crosses crates. Wispr touched an enum variant, an error variant, a cargo
   feature and a match arm in `pipeline`. The compiler listed every site in one pass. Settings
   files that name `wispr` now fail to parse: a behaviour change to log.
10. The `jobs` sketch exposed two design gaps in 85 seconds:
    - mc's 11 rows "written, extraction failed for good" have a note on disk and a failed job.
      The `Job` enum cannot hold both unless each pipeline step is its own job, or `Succeeded`
      carries an extraction failure. Decide before dispatch.
    - Attempt counters cannot live in `WaitingRetry`, since `Leased` drops them and the next
      failure restarts at attempt 1. Store one counter per wait kind on the job row.

## Recommended method

Pass 1 stays mechanical. Pass 2 is where judgement goes. Shared foundations land before any
fan-out, so feature agents never edit shared files.

### Pass 1 runbook (target 15 minutes)

Inputs: feature id from the port spec, its source crates and files, the lifefs target crate.

1. List the crate closure:
   `cargo metadata --offline --format-version 1 --no-deps --manifest-path <src>/Cargo.toml`.
   For a feature inside a large crate (`app`, `pipeline`), copy only the named files.
2. Import each crate:
   `python3 -I tools/port/import_crate.py <src_ws> <lifefs_ws> <crate>`.
   The script renames the package to `lifefs-<name>`, adds missing workspace deps, and aliases
   sibling crates.
3. Rename product strings: `ast-grep scan -r tools/port/rename-product-strings.yml -U crates/<c>`.
   Then grep for leftovers: `rg -n 'meetingcapture|meeting-capture|mrec' crates/<c>`.
4. Replace a crate-local `[lints]` table with `[lints] workspace = true`.
5. Run `cargo check --offline -p lifefs-<c>`. Fix imports and paths only. Do not change logic.
6. Run `cargo clippy -p lifefs-<c> -- --cap-lints warn` and save the debt list to the feature's
   handoff file.

Done when: `cargo check --workspace` is green, no product strings remain, and the handoff file
lists the clippy debt, files over cap, and every behaviour that depends on a file, column or
env var.

### Pass 2 runbook (target 90 minutes)

Inputs: the pass-1 handoff, the port spec section ("hidden state", "rewrite" notes), lifefs docs.

1. State (rewrites only, 30 to 45 min). Write the lifecycle enum, its event enum and a pure
   `step` in `core`. Take states from the live column combinations:
   `sqlite3 -readonly "file:<db>?mode=ro" "select <state cols>, count(*) from <t> group by ..."`.
   Write a `legacy` mapping from the old row to the enum. It feeds the import and the oracle.
2. Store (rewrites only, 30 to 45 min). Postgres tables, transitions table, lease SQL, sqlx
   offline cache. Use a timestamped migration name (`<UTC yyyymmddhhmmss>_<feature>.sql`).
3. Lint debt (10 to 30 min). Fix every deny lint: replace indexing with `get`, `unwrap` with
   `?` or a typed error, `let _ =` with handled results, wildcard arms with listed variants.
4. Size (10 to 20 min). Split each file over 400 lines by domain job. Re-export moved items so
   callers do not change. The trial split took 19 s per file.
5. Types (10 to 20 min). Newtype every id, enum every closed set, `deny_unknown_fields` on
   boundary types, derive `specta::Type` or `ts_rs::TS` where TypeScript reads the type.
6. Wiring (10 to 30 min). Move callers to the new API. Use `rust-analyzer ssr` for type-aware
   moves and ast-grep for syntax moves.
6b. Libraries and depth (10 to 20 min). Replace hand-rolled code that a maintained library covers.
   Merge pass-through modules into their callers. Remove links to modules at the same level.
7. Checks: `cargo clippy --workspace -- -D warnings`, `cargo shear`, the file-size script,
   codegen regenerate with no git diff.
8. Manual run: one real input through the feature (see the oracle section, single-meeting mode).

Done when: all checks in step 7 are green, the manual run output matches the oracle for one real
meeting, and the handoff lists any behaviour change on purpose.

### Rules for agents

- Pass 1 is one commit with copied code, renames and import fixes only. Pass 2 is separate
  commits, reviewed as a diff against pass 1.
- The handoff lists live-test steps and the evidence to expect. No tests are written.
- One feature per worktree and per agent. One handoff file per feature, copied from
  `tools/port/handoff-template.md` to `.scratch/<date>-port/<feature>.md`.
- The root `Cargo.toml` already lists every dependency of both apps. `just check` allows unused
  workspace dependencies for that reason.
- Never edit the root `Cargo.toml`, `core` enums, the CLI command list or the Tauri command list.
  Request the change in the handoff. The integrator applies these in one serial queue.
- Stop and report when the port spec and the source disagree, or when a design decision is open.

## Parity oracle

Purpose: check features once, in bulk, against months of real calls. It is a cutover check tool.
It follows the shadow stages in `cutover-plan.md`.

### Inputs

- A read-only APFS clone of the data folder: `cp -c -R "<MC data>" <oracle>/mc-data`. The clone
  costs no disk until a file changes, and the live app keeps writing to the original.
- `jobs.sqlite` from the clone: per meeting `input_kind`, `input_path`, `input_revision`,
  `calendar_match_json`, `extraction_json`, `note_path`, section hashes.
- Live notes under `~/knowledge/areas/meetings/`, opened read-only.

### Two engines side by side

Pass 1 gives the old code as plain library crates. Build a binary `oracle` in a scratch
workspace that links both:

- `legacy`: the unrefactored pass-1 copies (`lifefs-sources`, `lifefs-pipeline` render and
  timeline, `lifefs-jobs`).
- `lifefs`: the refactored crates.

Each stage runs both engines on the same input and compares serialized output. Old code runs
in-process, so the oracle needs no running mc app and no network.

| Stage | Input | Compare | Determinism |
|---|---|---|---|
| Parse | browser-call and huddle logs (TranscripTonic is out of scope: decision 41) | transcript JSON equal | full |
| Job state | `meetings` rows | `legacy::job_from_legacy(row)` equals the state lifefs imports | full |
| Timeline merge, echo drop | parsed transcript + stored STT replies (cached by SHA-256) | segment list equal | full |
| STT window decision | stems metadata + cached replies | chosen windows equal; zero new requests | full |
| Calendar match | stored calendar events | `event_id` equal | full |
| Render | stored `extraction_json` + calendar match | note bytes equal, per-section SHA-256 equal to the live note | full |
| Extraction | transcript through `AgentRunner` | every citation passes the quote check; same section set | LLM, so structure only |

### Output

- `oracle run --stage <s> [--meeting <id>]` writes `.scratch/<date>-oracle/<stage>.json`: per
  meeting `equal`, `expected`, `differs` (with section names and field paths), `missing`, or
  `not-built` (no lifefs code for the stage yet).
- The job-state stage reads the store `lifefs import mc` wrote, through `--database-url` or
  `DATABASE_URL`. It compares the meetings the store holds plus every TranscripTonic row;
  `--expect transcriptonic-skipped` accepts those as absent (decision 41).
- The terminal prints counts per stage. It never prints transcript or note text.
- `oracle show <meeting> <section>` opens one diff for the user, on request only.
- Single-meeting mode is the pass-2 manual run. Bulk mode runs before each cutover stage.

Accept: render and parse stages are byte equal for all 141 meetings, except intended changes
listed in a handoff. Each intended change is a named rule in the oracle (`--expect <rule>`), so a
known difference does not hide new ones.

## Parallelism plan

Measured: one cold `cargo check` of the pipeline closure used 370% CPU for 24 s and 840 MB of
`target/`. A Tauri desktop build will need several GB per worktree.

- Mac (8 cores, 16 GB): 3 worktrees at once. Each gets its own `CARGO_TARGET_DIR` and shares
  compiled deps through `RUSTC_WRAPPER=sccache` (installed). Use it for macOS FFI, Tauri and
  Swift work.
- VM `afk-agents` (8 cores, 22 GB, docker, bun): 3 worktrees. Use it for `core`, `store` with
  Postgres in docker, `server`, parsers, `projector`, `pipelines`, the extension and the React
  UI. Rsync source in; never rsync `target/`.
- Ceiling: 6 agents. The real limit is review. Each slot needs 30 to 45 minutes of human review
  and manual run, so expect 6 to 8 features per full day.

### Conflict hotspots and their fix

| File or area | Conflict | Fix |
|---|---|---|
| Root `Cargo.toml` deps | every import adds deps | foundation lands the union of both repos' workspace deps; agents never edit it |
| `Cargo.lock` | every dep change | never merge by hand; take one side and run `cargo check` to regenerate |
| `core` ids and closed enums (`SourceKind`, `Job`, `Call`, `Platform`) | shared variants | land in foundation; later variants go through the serial queue |
| Migrations | numbering | timestamped file names per feature |
| `.sqlx/`, `openapi.json`, `src/gen/` bindings | generated | regenerate after merge; never merge by hand |
| CLI subcommand list, Tauri command list, settings schema | one list | one file per entry plus a registry line; the integrator adds the line |
| Telemetry event names | string drift | an enum in `telemetry`, extended through the queue |
| LikeC4 model, docs-site page list | every crate adds an element, view and page | one model file per crate under `architecture/crates/`; every `content/*.mdx` page is published with no list edit |
| `apps/docs-site/generated/libraries.md`, `tools/oracle/Cargo.lock` | regenerated by any dep change | integrator only: take ours, then rerun `bun scripts/arch-check.ts` and `cargo update -w` |

Published rates: 19.8% to 41.7% of concurrent agent PR pairs conflicted (arXiv 2607.04697). The
partition above keeps agents on disjoint files.

### Running a phase

Phase 1 took 3.5 hours for 14.5 slots. These rules come from where it lost time.

- Before dispatch, mark the crate most others depend on. Split it into a schema-and-API slot and
  separate slots for each trait it implements, so dependants start on the API.
- Ask scope questions per source in the plan: which sources, how much history, and whether the
  input is kept or one-time.
- Check each brief's done-when against the roadmap and the code. A brief must not ask for a
  stage that is not built yet.
- Bulk jobs start with a timed sample. A full run follows only when the sample's rate fits.
- Builds run on afk-agents through `just vm <worktree> <command>`, never on the Mac. Run
  `just vm-clean` after each merge wave: each worktree's target folder is 1 to 4 GB.
- `just check` builds the oracle too, because a merge can break a crate no branch touched.
- Agents follow `tools/port/agent-rules.md`. The integrator resolves additive conflicts with
  `tools/port/union-resolve.py`, with rerere on.

### Foundation order (serial, before fan-out)

1. Workspace skeleton: root manifest with the dep union, lints, `clippy.toml`, file-size script,
   `just check`, the import script and the ast-grep rules. Run `cargo fetch` once.
2. `core`: ids, closed enums, transcript types from mc `sources`, `Job` enum and `step` from the
   trial, with the two design gaps settled.
3. `telemetry` (F1, lift).
4. `store`: Postgres, sqlx, jobs and transitions, lease SQL.
5. Codegen: ts-rs for extension messages, tauri-specta for desktop commands, utoipa for HTTP.
6. Desktop shell with command and tray registries (mc F26 base, mrec 9.8).
7. Minimal `AgentRunner` (claude-code).
8. `oracle` skeleton linking the pass-1 legacy crates.

That is 8 slots. After them, features fan out by layer: sources and parsers, then pipelines,
then capture, then UI.

## Revised estimate

A slot is 2 hours of wall clock: agent work plus 30 to 45 minutes of human review and the manual
run. An evening is 3 hours. Port-spec evenings included test writing; this plan defers tests.

| Class | Examples | Pass 1 (measured) | Pass 2 | Slots per feature | Fits 2 h? |
|---|---|---|---|---|---|
| Pure Rust lift | stt, sources, call-folder, telemetry, detectors, native-host | 7 to 35 s per crate | lint debt, splits, newtypes | 1 | yes |
| State rewrite | jobs F3, call intake F9, call stream F10, orchestration F15, retention F23 | seconds | enum, step, Postgres store, caller rewiring | 2 (F3 fits 1 if decisions are settled) | no, 2 slots |
| Tauri-coupled | settings F5, shell F26, mrec 9.8 to 9.11 | not crate-wise: `app` is 15k lines | extract files from `app`, tauri-specta, registries | 2 | no |
| macOS FFI | huddle captions F11, video F20, F21 | seconds (huddle, cidre built green) | lints, unsafe module boundaries | 1 to 2 | yes for code; manual run needs a real call and TCC grants |
| Capture helper | F18 (12.7k lines), mrec 3.3, 3.4 | seconds | `Call` enum, crash-safety checks with `kill -9` | 5 | no |
| JS extension | F7, F21 tab video | copy is instant | JS to strict TS, Zod at edges, ts-rs types, 300-line cap | 3 for F7 | no |
| React UI from mrec | 9.1 to 9.7 screens | copy is instant; 23 files over 300 lines | split, tokens, generated client | 1 per screen | yes, after the shell lands |
| Swift helpers | mrec capture-audio, Nemotron diarize (4.8k lines) | copy; build with `swiftc`, not mrec scripts | little; Swift is outside the Rust rules | 1 to 2 | code yes; verification needs devices |

meeting-capture per feature, in slots: F1 1, F2 2, F3 2, F4 1, F5 2, F6 1, F7 3, F8 1, F9 2,
F10 2, F11 1, F12 2, F13 2, F14 1, F15 2, F16 2, F18 5, F19 1, F20 2, F21 2, F22 1, F23 1,
F24 2, F25 1, F26 2, F27 1, F28 1. Sum: 46 slots.

| Item | Slots | Evenings (3 h) |
|---|---|---|
| mc features | 46 | 31 |
| Shared foundations | 8 | 5 |
| Oracle runs and fixes from diffs | 6 | 4 |
| mc total | 60 | 40, against 109 |
| mrec (about 32 units after removing overlap with mc, 1.7 slots each; no dictation) | 55 | 37, against 130 |
| Hardening phase (tests deferred from both) | | 15 to 20 |

Risks to the estimate:

- The trial measured mechanical work only. No rewrite against Postgres or Tauri was finished.
  The `jobs` remainder (counters, store, 52 call sites in 15 files, import of 141 rows) is about
  2 to 2.5 hours.
- Manual runs on capture need real calls. Calls do not happen on demand, so capture slots can
  stall for a day.
- Open design decisions block dispatch. Each unresolved one costs a slot in rework.

## Tools

Installed and used in the trial: `ast-grep` 0.51.2 (rename codemod), `cargo-shear` (unused deps),
`sqlite3 -readonly` (state combinations). Installed, use later: `sccache`, `cargo-nextest`,
`taplo`, `typos`, `rumdl`, `jq`, `rust-analyzer` (has `ssr` and `search` CLI subcommands).

| Tool | Why | Install | Priority |
|---|---|---|---|
| sqlx-cli | migrations and the offline query cache for `store` | `cargo install sqlx-cli --no-default-features --features postgres,rustls` | needed in foundation 4 |
| difftastic | structural diffs for `oracle show` | `brew install difftastic` | needed for the oracle |
| cargo-modules | module tree before splitting a large file | `cargo install cargo-modules` | useful in pass 2 |
| cargo-public-api | confirm a split kept the public API | `cargo +stable install cargo-public-api --locked` plus a nightly toolchain | optional |
| git-filter-repo | import with history | `brew install git-filter-repo` | skip: cite the source commit in each port commit instead |
| cargo-depgraph | crate graph | `cargo install cargo-depgraph` | skip: `cargo metadata` plus the import script covers it |
| comby | text-shaped rewrites | `brew install comby` | skip: ast-grep covers Rust, TS and TSX |

Key research sources: ast-grep (<https://ast-grep.github.io/guide/quick-start.html>), rust-analyzer
CLI flags
(<https://raw.githubusercontent.com/rust-lang/rust-analyzer/master/crates/rust-analyzer/src/cli/flags.rs>),
strangler fig (<https://martinfowler.com/bliki/StranglerFigApplication.html>), agent PR conflicts
(<https://arxiv.org/abs/2607.04697>), migration speed reports (<https://arxiv.org/abs/2504.09691>,
<https://airbnb.tech/?p=366>, <https://claude.com/blog/ai-code-migration>).
