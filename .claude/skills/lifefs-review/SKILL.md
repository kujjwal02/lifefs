---
name: lifefs-review
description: Review a lifefs change against the project review guidelines (explicit state, module boundaries, root-cause fixes over hacks, append-only data, strong types, dead code, file size, architecture model, design). Use when asked to review a diff, branch, PR or commit in lifefs, before merging, or after finishing a feature.
---

# lifefs review

## Steps

1. Find the change. Default: `git diff main...HEAD` plus uncommitted changes. Use the target the
   user named if any.
2. Read `docs/review-guidelines.md` in full. Read `docs/engineering-standards.md` and
   `docs/architecture-docs.md` sections that the diff touches.
3. Run the cheap checks and keep only their failures:
   - `just check 2>&1 | tail -60`
   - `just arch-check 2>&1 | tail -30`
   If a recipe does not exist yet, say so in the report. Do not work around it.
4. Name the invariants the change touches (for example "no content is stored while paused", "a
   call ends once"). For each one, list every code path that can break it across the whole
   feature, not only the changed lines, and mark each path holds or breaks. A finding in the diff
   means the same class of bug may exist elsewhere: search for it.
5. Review the diff against every section of the guidelines. Read the surrounding code for any
   state type, `match`, SQL or boundary type the diff changes.
6. If the diff touches `apps/desktop`, `apps/extension`, `apps/docs-site` or `packages/ui`, run
   `/impeccable audit <changed paths>` and fold all its findings in.
7. Check the per-feature rule: model elements, a flow view, a concept page.
8. For module design, load the `codebase-design` skill and apply the deletion test to every new
   module and trait in the diff.
9. For a bug fix, check section 18: find the root cause in the commit message, then confirm the
   fix sits in the module that owns it. Treat any quick fix or hack as High, even when it works.
10. Check `docs/production-readiness.md` for the feature: first run, settings instead of hard-coded
   values, scopes, export, uninstall, user-facing errors.
11. Sweep for dead code (section below). The compiler and ESLint only catch private items, so
   search by hand for the rest.

## Dead code sweep

Dead code is a Medium finding. Dead code the diff created is High: the change must delete it.

- For every item the diff removes a call to, search for its remaining callers with
  `rg -w <name>` across the workspace. No caller left means delete the item, its tests, its docs
  rows and its registry fields.
- For every `pub` or exported item the diff adds or touches, find a caller outside its own module.
  A `pub` item with no caller outside its crate becomes private or goes.
- Search the touched crates and packages for hidden dead code: `#[allow(dead_code)]`,
  `#[allow(unused...)]`, `_`-prefixed fields and bindings that hold a value nobody reads, items used
  only from `#[cfg(test)]`, and commented-out code.
- Check every boundary list for entries with no user: Tauri commands no frontend calls, routes no
  client calls, `ApiRoute` or scope variants no handler uses, settings no code reads, telemetry
  registry fields no log line writes, CSS classes and components nothing renders, migrations'
  columns no query reads, feature flags and enum variants no code constructs.
- Check docs, the LikeC4 model and concept pages for elements that name deleted code.
- Report each dead item with the proof (the `rg` command and its empty result) and the deletion.

## What to hunt first

- Booleans or nullable fields that encode a lifecycle. A `match` with a `_` arm on a domain enum.
- A transition that does IO inside `step`.
- An import against the dependency direction, or one source importing another.
- A derived table that became the only copy of a fact.
- Personal data, tokens or message bodies in logs, fixtures or commits.
- Errors swallowed: `let _ =`, `.ok()` on a `Result` that matters, empty `catch`.
- Developer assumptions: a home path, an email domain, a time zone or a setup step outside the UI.
- Overengineering (section 10): code for a later phase, an unused option or abstraction, or a
  special path for a rare edge case that a graceful, documented failure would cover. Ask of each
  new branch, type and setting: "what happens if we delete this?" If the answer is "a rare case
  fails cleanly", recommend deleting it and adding a known limit.
- Rare edge cases that fail without a clear error, or lose or corrupt data. These are never
  acceptable as known limits.
- Quick fixes (section 18): a retry, sleep, raised limit or timeout with no stated cause, a
  special case for one value or caller, a copy of logic, a debug-only path, a fix in the caller
  instead of the module that owns the cause. Name the module that should change and how.
- Hand-written code for a job a maintained library does, with no stated reason (section 16).
  Search crates.io or npm before accepting it, and name the library in the finding.
- Shallow modules, pass-throughs and new cross-links between modules at the same level
  (section 17). Run `cargo metadata --format-version 1 --no-deps` or `just arch-check` and compare
  the crate graph before and after the change.

## Report

One line per finding, grouped High, Medium, Low:

`[High] state-explicit: crates/core/src/call.rs:42 uses is_paused + ended_at; add Call::Paused.`

- Report every finding at every severity. Never cap the count, and never stop at the first few.
  One complete review costs less than another round.
- Before writing the report, make a second pass over each invariant table and each guideline
  section, and look for what the first pass missed.
- Name the guideline section, the file and line, and the fix.
- End with the invariant tables, then the check commands run and the last lines of their output.
- No praise and no summary of the diff.
