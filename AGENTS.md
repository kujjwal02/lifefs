# lifefs

Personal context store for work and life: meetings, chat, mail, calendars, and later actions.
Rust server with Postgres, Tauri desktop app with tray, Chrome extension, iOS later.

## Read first

| File | Contents |
|---|---|
| `docs/roadmap.md` | Phases, done-when checks, status |
| `docs/architecture.md` | Processes, data layers, crates, source contract, lifecycles |
| `docs/engineering-standards.md` | Types, lints, file caps, runtime checks, the deferred test plan |
| `docs/review-guidelines.md` | What every change must pass |
| `docs/architecture-docs.md` | LikeC4 model, docs site, `just arch-check` |
| `docs/design.md` | Visual direction, motion tokens |
| `docs/production-readiness.md` | What every feature needs to ship to the public |
| `docs/live-testing-and-review.md` | `just dev`, dev inspector, oracle, review flow |
| `docs/decisions.md` | Accepted, proposed and open decisions |
| `docs/telemetry.md` | Logs, crashes, privacy registry, detectors, backend |
| `docs/port/` | Port method, feature specs for meeting-capture and mrec, cutover plan |

## Rules

- Every lifecycle is one enum with a pure `step` function. No boolean or nullable state.
- A source is one crate behind the `Source` trait. Sources never import each other.
- Observations are immutable. Derived data must be rebuildable from them.
- Model calls go through `AgentRunner` only.
- Use a maintained library before writing code. Hand-written code needs a stated reason.
- Build deep modules: small interfaces, few links between modules. Use the `codebase-design` skill.
- Ports follow `docs/port/method.md`: bring in, then refactor. Never edit shared files from a
  feature worktree; request the change in the handoff.
- Log fields come from the telemetry registry. Content never reaches logs.
- Docs and the LikeC4 model cover built code only. A feature adds its model elements, view and
  concept page in the change that builds it. Plans stay in `docs/` and are not published.
- No automated tests until the hardening phase. `just check` and review gate each change.
- Live runs gate a batch of changes, not each change: run them once, at the end, when the batch
  is merged. Every handoff lists its live-test steps and the evidence to expect for that run.
- Run the `lifefs-review` skill before calling a feature done, and again after its bug fixes.
- Fix the root cause in the module that owns it. No quick fixes or hacks, even when a hack is
  faster.
- UI work uses the impeccable skill. Run `/impeccable audit` on changed screens.
- Stored times are UTC. Times shown to the user follow the server `time_zone` setting, labelled
  as a UTC offset (decision 127).
- No secrets, tokens, client data or call media in commits.
- Temp files go in `.scratch/` (gitignored).

## Commands

- `just check`: every static check. It is the gate for a change.
- `just fmt`: run every formatter.
- `just dev [afk-agents]`, `just dev-stop`, `just logs [service]`: the dev loop.
- `just review <branch> [base]`: checks, a `difft` diff and files near their size cap.
- `just docs`: the docs site at localhost:4321.
- JS runs on bun only, never node: bun workspaces, `bun install` at the repo root, `bun x --bun`.

## Machines

- Mac: desktop app, capture, extension. The installed app runs its own server and Postgres in
  `~/Library/Application Support/app.lifefs.desktop/server/`. The owner's live server keeps its
  Homebrew Postgres (`postgresql@17`, database `lifefs_live` on 127.0.0.1:5432); the app reaches
  it only when `LIFEFS_SERVER_URL` names it.
- `ssh afk-agents` (Ubuntu, x86_64, 8 cores, 22 GB, docker): test Postgres, the server on Linux,
  integration runs, long builds. It cannot build macOS capture crates.
  `just sync-remote` copies the source to `~/lifefs-sync` on the VM. `~/lifefs` there is the old
  prototype repo; leave it untouched.
