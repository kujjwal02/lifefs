# Handoff: {feature}

Copy to `.scratch/{YYYY-MM-DD}-port/{feature}.md`. Fill every section. Write "none" when a section
is empty.

## Source

- Repo and commit: {mc at `{sha}` or mrec at `e4a898c`}
- Spec ids: {F.. or m..}
- Paths copied: {source path} to {lifefs path}, one per line

## What moved

{Crates, modules and UI files brought in, and what each does in one line.}

## Behaviour changed on purpose

{Each change with its reason and the oracle rule name (`--expect {rule}`).}

## Lifecycle

{The enum, its events and the transition table, or "no lifecycle".}

## Shared-file requests

{Changes needed in the root `Cargo.toml`, `core` enums, the CLI command list or the Tauri command
list. The integrator applies them.}

## Lint and size debt

{Clippy findings left for pass 2, files over cap with line counts.}

## Hidden inputs

{Every behaviour that depends on a file, a column, an env var or a setting.}

## Live-test steps

| Step | Command or action | Evidence to expect |
|---|---|---|
| 1 | | |

## Open questions

{Points where the spec and the source disagree, or a decision is open.}
