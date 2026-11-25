# Engineering standards

`just check` runs every check below. Lefthook runs the fast ones before each commit and the rest
before each push. CI runs `just check` on macOS for each push.

`just check` runs its groups at the same time through `scripts/run-parallel.sh`: Rust lints, the
oracle lint, the two generators, file checks, and the web group (format, package typechecks, then
the root typecheck, ESLint, the architecture check and knip together). Each group keeps its steps in
order. The script prints the output of every group and exits 1 when any group failed. Run one
group alone, for example `just check-rust`, to see its output without the others. On the VM,
`scripts/vm.sh` sets the cargo target dir through a VM-only `.cargo/local.toml` and never through
`CARGO_TARGET_DIR`: sccache hashes every `CARGO_*` variable, so a per-worktree value keeps
dependencies from hitting the shared cache.

Every checkout has its own cargo target dir. Cargo names a workspace crate's artifacts and
fingerprints by its path inside the workspace, so two checkouts that share a target dir write the
same files. Cargo then judges them fresh by the source mtimes of whichever checkout builds next,
and a build links another tree's `lifefs_core` or skips another tree's build script.
`just worktree <name> <branch> [base]` adds a worktree at `../lifefs-wt/<name>` whose
`.cargo/local.toml` sets the target dir `../lifefs-wt-target/<name>` and the sccache wrapper.
The tracked `.cargo/config.toml` includes that untracked file and pins the Postgres release the
server embeds.
sccache shares compiled dependencies, but each target dir holds its own copy: plan 4 to 9 GB per
worktree. `just worktree-remove <name>` deletes both, and `just worktree-targets` lists target
dirs whose worktree is gone.

## Strong types everywhere

One source of truth per contract, and generated types on every other side.

| Contract | Source of truth | Generated for |
|---|---|---|
| HTTP API | Rust handler types with `utoipa` | `openapi.json` (committed), TypeScript via `openapi-typescript` + `openapi-fetch`, Swift via `swift-openapi-generator` later |
| Tauri commands and events | Rust types with `specta` | `apps/desktop/src/gen/bindings.ts` via `tauri-specta` |
| Extension to desktop messages | Rust enums in `core` | TypeScript via `ts-rs` |
| LLM output | Rust types with `schemars` | JSON schema passed to the agent runner |
| SQL | Postgres schema | Rust via `sqlx::query_as!` checked at compile time (offline `.sqlx/` cache committed) |

`just check` regenerates `openapi.json`, the API client, the extension types and the desktop
bindings into `.scratch/check-gen/` and fails when `diff` shows a difference from the files as the
git index holds them (`scripts/diff-index.sh`), so stage a regenerated file before `just check`. On
the VM, `scripts/vm.sh` stages the whole working tree first, so the diff there compares the working
tree you synced. It never rewrites tracked files. `just openapi`, `just extension-types` and
`just bindings` write them in place.

`just check-rust` also fails on a `.sqlx/` query file that no `sqlx::query*!` macro reads
(`scripts/check-sqlx-cache.ts`). sqlx names each file by the SHA-256 of the query text, so the
check hashes each macro's SQL and needs no database. `cargo sqlx prepare --workspace` against a
database rewrites the folder.

`just check-dead-code` runs knip over the TypeScript workspaces with `knip.jsonc`, inside
`just check-web`. It reports unused files, exports and dependencies, and it follows imports in CSS
and MDX. Generated folders are exempt from unused exports only. A knip ignore entry names the
loader knip cannot see.

Rust rules:

- IDs are newtypes. Units go in names. Closed sets are enums.
- `#[serde(deny_unknown_fields)]` on every inbound type at a process boundary.
- Parse, don't validate: a constructor returns the checked type or an error naming the field.

TypeScript `tsconfig` flags: `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`,
`noImplicitOverride`, `noPropertyAccessFromIndexSignature`, `noFallthroughCasesInSwitch`,
`verbatimModuleSyntax`, `isolatedModules`. No `any`, no `as` casts outside generated code, no
non-null `!`.

## Static checks

| Check | Tool | Settings |
|---|---|---|
| Rust format | rustfmt | `rustfmt.toml` |
| Rust lints | clippy | `pedantic` warn; `unwrap_used`, `expect_used`, `panic`, `todo`, `dbg_macro`, `print_stdout`, `wildcard_enum_match_arm`, `let_underscore_must_use`, `indexing_slicing` deny; `-D warnings` in `just check` |
| Function size | clippy `too_many_lines` | `too-many-lines-threshold = 60` in `clippy.toml` |
| Complexity | clippy `cognitive_complexity` | threshold 15 |
| Unsafe | rustc | `unsafe_code = "forbid"` except in OS adapter crates (see below) |
| Licences, advisories, sources | cargo-deny | MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, MPL-2.0, Unlicense; crates.io only |
| Unused dependencies | cargo-shear, run by `scripts/check-unused-deps.ts` | none in a crate manifest; the root manifest may list workspace dependencies no crate uses |
| TOML format | taplo | |
| Spelling | typos | |
| TS and React lints | ESLint with `typescript-eslint` `strictTypeChecked`, `eslint-plugin-react-hooks`, `eslint-plugin-react-compiler`, `eslint-plugin-jsx-a11y` | `switch-exhaustiveness-check`, `no-floating-promises`, `max-lines` 300, `max-lines-per-function` 60 |
| TS format | Biome (format only) | |
| Types | `tsc --noEmit` per package | |
| Markdown | rumdl | |
| Architecture | `just arch-check` | see [architecture docs](architecture-docs.md) |
| UI quality | impeccable `detect` | on `apps/desktop`, `apps/extension`, `apps/docs-site` |

### Unsafe code

The workspace forbids unsafe code. An OS adapter crate is the exception: a crate whose job is to
call an OS API that has no safe binding. The adapter crates are `desktop-macos` (AppKit and
UserNotifications), `accessibility` (the macOS accessibility API) and `capture` when it lands.

- An adapter crate restates the workspace lints in its own `[lints]` table with
  `unsafe_code = "deny"`, since `forbid` cannot be lowered below the workspace.
- It may allow unsafe code at the crate root, or in the one module that calls the OS. Prefer the
  module.
- Every `unsafe` block has a `// SAFETY:` comment that says why the call is sound.
- The crate exposes safe functions only. No other crate holds unsafe code.

### File size

No file grows past its cap. `scripts/check-file-size.ts` walks tracked files and fails with the
path, the line count and the cap.

| Kind | Cap (lines) |
|---|---|
| `*.rs` | 400 |
| `*.ts`, `*.tsx` | 300 |
| `*.css` | 300 |
| `*.sql` migration | 200 |
| `*.md` in `docs/` | 600 |

Generated files, lockfiles and `openapi.json` are exempt by path list in the script. An exemption
for a hand-written file needs a line in that list with a reason. Split a large file by domain job.

## Runtime checks

- Server: every inbound body passes serde with `deny_unknown_fields`, then domain constructors.
  Postgres enforces enums, foreign keys, `NOT NULL` and CHECK constraints as a second line.
- Untrusted TypeScript input (Meet page data, `chrome.storage`, native messages, URL params) passes
  a Zod schema at the edge. Data from the generated API client is trusted.
- `debug_assert!` on invariants inside step functions. Release builds log a violated invariant as
  an error event with the correlation id.
- Every external call has a timeout in its name or config (`request_timeout_ms`).
- Every job attempt records its error. `/health` reports each source connection state.
- React error boundaries per route report to telemetry with the route name.

## Tests

No automated tests until the hardening phase in `docs/roadmap.md`. Until then:

- `just check` (types, lints, file caps, codegen diffs, `just arch-check`) is the gate.
- Features are checked by hand on real data. Phase 2 adds a proof week of real calls and the e2e
  drivers.
- Keep code testable: pure `step` functions, IO in the shell, no global state.

The plan for that phase:

| Kind | Tool | Scope |
|---|---|---|
| Unit | cargo-nextest | step functions, parsers, renderers |
| Property | proptest | step functions: no event sequence reaches an illegal state |
| Snapshot | insta | rendered notes, prompts, OpenAPI |
| Store | nextest + a throwaway Postgres database per test | migrations and queries |
| Source | recorded fixtures with personal data removed | one per source |
| UI | Vitest + Testing Library; Playwright for flows | state unions, keyboard paths |
| Extension | Vitest in Node | pure session rules, as in mc-meet |
| Telemetry | canary-string test | no content field reaches logs, dumps, bundles or uploads |

## Libraries and modules

- Use a maintained library before writing code. Hand-written code needs a stated reason: see
  section 16 of `docs/review-guidelines.md`.
- Build deep modules with small interfaces and few links between them: see section 17.

## Idioms

- Rust: edition 2024, `thiserror` per library crate, `anyhow` only in binaries, `tokio` only,
  `tracing` for logs, no global state, builders only for types with five or more optional fields.
- React: function components, hooks, TanStack Query for server state, TanStack Router with typed
  routes, local state in `useReducer` over a discriminated union for anything with more than two
  states. No global store until two screens share client-only state.
- JS runtime: bun only, never node. `bunfig.toml` sets `[run] bun = true`; call tools as
  `bun x --bun <tool>`.
- CSS: Tailwind v4 with design tokens from `packages/ui`. No inline hex colours.
- Migrations: never edit an applied migration, comments included. sqlx checksums the whole file,
  so a database that applied the old bytes refuses to start. Put a change in a new migration.
