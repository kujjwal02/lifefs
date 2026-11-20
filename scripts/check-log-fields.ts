// Fails when a tracing macro in Rust code uses a field key that is not in the telemetry registry.
// The JSON-lines layer also drops unknown keys at run time; this check catches them before a run.
import { $ } from "bun";
import { z } from "zod";

const TRACING_MACROS = [
  "trace",
  "debug",
  "info",
  "warn",
  "error",
  "event",
  "span",
  "trace_span",
  "debug_span",
  "info_span",
  "warn_span",
  "error_span",
] as const;

// Macro arguments that configure the record instead of naming a field.
const MACRO_SETTINGS = new Set(["target", "parent", "name", "level", "follows_from"]);

const registrySchema = z.array(z.object({ key: z.string(), class: z.string(), doc: z.string() }));
const matchSchema = z.array(
  z.object({
    file: z.string(),
    text: z.string(),
    range: z.object({ start: z.object({ line: z.number() }) }),
  }),
);

const registryJson = await $`cargo run --quiet -p lifefs-telemetry --bin telemetry-fields`.text();
const registryKeys = registrySchema.parse(JSON.parse(registryJson)).map((field) => field.key);
const knownKeys = new Set(registryKeys);

const failures: string[] = [];
// `lookup` binary-searches the registry, so a key out of order would be dropped as unknown.
for (const [index, key] of registryKeys.entries()) {
  const previous = registryKeys[index - 1];
  if (previous !== undefined && previous >= key) {
    failures.push(`crates/telemetry/src/registry.rs: \`${key}\` must sort after \`${previous}\``);
  }
}

const rule = {
  id: "tracing-macro",
  language: "rust",
  rule: {
    kind: "macro_invocation",
    has: { field: "macro", regex: `^(tracing::)?(${TRACING_MACROS.join("|")})$` },
  },
};
const matchesJson =
  await $`bun x --bun ast-grep scan --inline-rules ${JSON.stringify(rule)} --json=compact crates apps/desktop/src-tauri`.text();
const matches = matchSchema.parse(JSON.parse(matchesJson === "" ? "[]" : matchesJson));

// A field is `key = value`, `key = %value`, `key = ?value`, `%key` or `?key` at argument level.
const FIELD_PATTERN = /(?:^|[,(])\s*([%?]?)([a-z_][a-z0-9_.]*)\s*(=(?!=)|(?=[,)]))/g;

for (const match of matches) {
  const argumentsText = match.text.replace(/"(?:[^"\\]|\\.)*"/g, '""');
  for (const found of argumentsText.matchAll(FIELD_PATTERN)) {
    const sigil = found[1] ?? "";
    const key = found[2] ?? "";
    const isAssignment = (found[3] ?? "") !== "";
    if (!isAssignment && sigil === "") {
      continue;
    }
    if (MACRO_SETTINGS.has(key) || knownKeys.has(key)) {
      continue;
    }
    failures.push(
      `${match.file}:${String(match.range.start.line + 1)}: unknown log field \`${key}\``,
    );
  }
}

if (failures.length > 0) {
  console.error(`${failures.join("\n")}\nAdd each key to crates/telemetry/src/registry.rs first.`);
  process.exit(1);
}
