---
name: lifefs-review
description: Review a lifefs change against the project review guidelines (explicit state, module boundaries, root-cause fixes over hacks, append-only data, strong types, file size, architecture model, design). Use when asked to review a diff, branch, PR or commit in lifefs, before merging, or after finishing a feature.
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
4. Review the diff against every section of the guidelines. Read the surrounding code for any
   state type, `match`, SQL or boundary type the diff changes.
5. If the diff touches `apps/desktop-ui`, `apps/extension`, `apps/docs-site` or `packages/ui`, run
   `/impeccable audit <changed paths>` and fold its high and medium findings in.
6. Check the per-feature rule: model elements, a flow view, a concept page.
7. For module design, load the `codebase-design` skill and apply the deletion test to every new
   module and trait in the diff.
8. For a bug fix, check section 18: find the root cause in the commit message, then confirm the
   fix sits in the module that owns it. Treat any quick fix or hack as High, even when it works.
9. Check `docs/production-readiness.md` for the feature: first run, settings instead of hard-coded
   values, scopes, export, uninstall, user-facing errors.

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

- Report every High and Medium finding. Cap Low at 10.
- Name the guideline section, the file and line, and the fix.
- End with the check commands run and the last lines of their output.
- No praise and no summary of the diff.
