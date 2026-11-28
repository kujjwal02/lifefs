# Rules for parallel phase agents

Read this file in full before you start. It applies to every agent in a parallel phase. The
integrator copies it into the phase's `.scratch/` folder and adds phase-specific lines.

## Places

- Main repo (read docs here, write handoffs here): `/Users/ujjwal/Documents/personal/lifefs`.
- Your worktree: `/Users/ujjwal/Documents/personal/lifefs-wt/<name>`, branch `p1/<name>`. Edit code
  only there.
- mc source, read-only: `/Users/ujjwal/Documents/personal/meeting-capture`.
- mrec source, read-only: `/Users/ujjwal/Documents/personal/meeting-recording`. The owner allowed
  lifting its code (decision 5).
- The mc S0 backup: `~/lifefs-backups/mc-<date>` on the Mac and the VM. Mode 700. Never write under
  mc's live data folder.

## Read first

`AGENTS.md`, `docs/engineering-standards.md`, `docs/review-guidelines.md`,
`docs/port/method.md` (pass 1 and pass 2 runbooks, "Rules for agents"), `docs/decisions.md`
(every accepted row binds), and the spec sections named in your brief.

## Building

- Never run cargo on the Mac: its disk is small. Run every cargo, just or bun command on
  afk-agents: `/Users/ujjwal/Documents/personal/lifefs/scripts/vm.sh <worktree> <command...>`.
  It syncs your worktree, runs `bun install` once, uses its own target dir and its own Postgres
  database (`$DATABASE_URL`, `lifefs_<name>`), then copies lockfiles, `.sqlx/` and `openapi.json`
  back.
- `SQLX_OFFLINE=true` is the default. Prefix `SQLX_OFFLINE=false` for `cargo sqlx prepare`.
- Cap output: `vm.sh <wt> bash -c 'cargo clippy ... 2>&1 | tail -40'`.
- `cargo fmt --all` is cheap; run it on the Mac in your worktree.
- Bulk work (imports, backfills, scans) runs first on a timed sample of about 1,000 records. Report
  the rate before the full run. Writes are set-based: one statement per batch, never per record.
- Copy files on the VM with `cp`, never `cp -al`: a hardlink lets your write change another
  agent's file.

## Code

- Lifecycles are one enum with a pure `step`. No boolean or nullable state.
- Name the domain job. No `data`, `info`, `item`, `result`, `temp`, `val`, `Helper`, `Base`,
  `process`, `build`. Units in names (`timeout_ms`). Comments say why, never what.
- A value compared in more than one place is a closed enum. Validate at entry, errors name the
  field and the valid options. No `default` arms in matches over our enums.
- Files stay under 400 lines. Log fields come from the telemetry registry. Content never reaches
  logs. Stored times are UTC; times shown to the user follow the server `time_zone` setting
  (decision 127).
- No automated tests (decision 7). `just check` plus a live run is the gate.
- Use a maintained library before hand-writing code.

## Secrets

Never print a config, settings or env file, even with a grep filter. Count or name keys only,
for example with `python3 -c` that prints key names. Redact token values in every log you write.

## Shared files

Never edit generated files (`apps/docs-site/generated/*`, `openapi.json`, lockfiles of other
workspaces) by hand; the integrator regenerates them after each merge. Never edit the root
`Cargo.toml`, `core` enums (unless you are the core agent) or another agent's crate. Write the
change you need under "Shared-file requests" in your handoff. The integrator applies it.
`Cargo.lock` changes from adding a crate are fine; commit them.

## Commits

- Pass 1 is one commit with copied code, renames and import fixes only. Pass 2 is separate
  commits. Commit in your worktree only. No push, no merge, no rebase of other branches.
- Message: imperative, one line, names the change.

## Handoff

Copy `tools/port/handoff-template.md` to
`/Users/ujjwal/Documents/personal/lifefs/.scratch/<date>-<phase>/handoffs/<name>.md` and fill every
section, including live-test steps with the evidence to expect.

## Stop rule

Stop and report when the spec and the source disagree on something no decision settles, when
a design decision is open, or when the brief asks for something the code cannot do yet. Do not
pick a substitute task.

## Reply

At most 20 lines: commit shas with one line each, the last lines of the final `just check` or
clippy run, shared-file requests, and open questions. A cap trims length, never findings.
