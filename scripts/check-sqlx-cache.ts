// Fails when `.sqlx` holds a query file that no `sqlx::query*!` macro in the workspace reads.
// `cargo sqlx prepare` replaces the folder only when it runs against a database, so a query that
// was edited or moved leaves its old file behind. sqlx names each file by the SHA-256 of the
// query text, so the check hashes every macro's SQL and needs no database.
//
// The SQL is a string literal, or literals joined with `+`. Inside a `macro_rules!` body, the
// chain may end in `+ $tail`: each call of that macro then supplies the tail as its first
// literal.
import { createHash } from "node:crypto";
import { readdir } from "node:fs/promises";
import { $ } from "bun";
import { z } from "zod";

const CACHE_DIR = ".sqlx";
const SOURCE_DIRS = ["crates", "apps", "tools"] as const;
const QUERY_MACRO = "(?:sqlx::)?(?:query|query_as|query_scalar)(?:_unchecked)?";

const matchSchema = z.array(
  z.object({
    file: z.string(),
    text: z.string(),
    range: z.object({ start: z.object({ line: z.number() }) }),
  }),
);
type Match = z.infer<typeof matchSchema>[number];

async function scan(kind: string, macroRegex?: string): Promise<Match[]> {
  const rule = {
    id: "sqlx-query",
    language: "rust",
    rule:
      macroRegex === undefined ? { kind } : { kind, has: { field: "macro", regex: macroRegex } },
  };
  const json =
    await $`bun x --bun ast-grep scan --inline-rules ${JSON.stringify(rule)} --json=compact ${SOURCE_DIRS}`.text();
  return matchSchema.parse(JSON.parse(json === "" ? "[]" : json));
}

// Rust's escapes. No JS library decodes Rust string literals, and the set is small and fixed.
const SIMPLE_ESCAPES: Record<string, string> = {
  n: "\n",
  r: "\r",
  t: "\t",
  "\\": "\\",
  "0": "\0",
  "'": "'",
  '"': '"',
};
const ESCAPE = /\\(?:\n\s*|x([0-7][0-9a-fA-F])|u\{([0-9a-fA-F_]{1,6})\}|([\s\S]))/g;

function decodeEscapes(body: string): string {
  return body.replace(ESCAPE, (whole, hex?: string, unicode?: string, simple?: string) => {
    if (hex !== undefined) {
      return String.fromCodePoint(Number.parseInt(hex, 16));
    }
    if (unicode !== undefined) {
      return String.fromCodePoint(Number.parseInt(unicode.replaceAll("_", ""), 16));
    }
    if (simple !== undefined) {
      const decoded = SIMPLE_ESCAPES[simple];
      if (decoded === undefined) {
        throw new Error(`unknown Rust escape \`${whole}\``);
      }
      return decoded;
    }
    // A backslash before a newline joins the lines and drops the next line's indent.
    return "";
  });
}

const LITERAL = /r(#*)"([\s\S]*?)"\1|"((?:[^"\\]|\\[\s\S])*)"/y;
const PLUS = /\s*\+\s*/y;
const MACRO_PARAMETER = /\$[a-z_][a-z0-9_]*/y;

/** The SQL chain that starts at the first literal at or after `from`. */
interface Chain {
  sql: string;
  /** Whether the chain ends in a `macro_rules!` parameter, so callers supply the tail. */
  isTemplate: boolean;
}

function readChain(text: string, from: number): Chain | undefined {
  const start = text.slice(from).search(/r#*"|"/);
  if (start === -1) {
    return undefined;
  }
  let position = from + start;
  let sql = "";
  for (;;) {
    LITERAL.lastIndex = position;
    const literal = LITERAL.exec(text);
    if (literal === null) {
      return undefined;
    }
    sql += literal[2] ?? decodeEscapes(literal[3] ?? "");
    PLUS.lastIndex = LITERAL.lastIndex;
    if (PLUS.exec(text) === null) {
      return { sql, isTemplate: false };
    }
    MACRO_PARAMETER.lastIndex = PLUS.lastIndex;
    if (MACRO_PARAMETER.exec(text) !== null) {
      return { sql, isTemplate: true };
    }
    position = PLUS.lastIndex;
  }
}

const failures: string[] = [];
const usedHashes = new Set<string>();
const useQuery = (sql: string) => usedHashes.add(createHash("sha256").update(sql).digest("hex"));
const where = (match: Match) => `${match.file}:${String(match.range.start.line + 1)}`;

for (const match of await scan("macro_invocation", `^${QUERY_MACRO}$`)) {
  const chain = readChain(match.text, match.text.indexOf("!"));
  if (chain === undefined) {
    failures.push(`${where(match)}: sqlx macro has no string literal to hash`);
  } else {
    useQuery(chain.sql);
  }
}

// ast-grep sees a `macro_rules!` body as tokens, so its query macros need a text search.
const templates = new Map<string, string>();
const queryInBody = new RegExp(`${QUERY_MACRO}!\\s*\\(`, "g");
for (const definition of await scan("macro_definition")) {
  const name = /macro_rules!\s*([A-Za-z_][A-Za-z0-9_]*)/.exec(definition.text)?.[1];
  for (const found of definition.text.matchAll(queryInBody)) {
    const chain = readChain(definition.text, found.index + found[0].length);
    if (chain === undefined || name === undefined) {
      failures.push(`${where(definition)}: sqlx macro in a macro_rules! body has no literal`);
    } else if (chain.isTemplate) {
      templates.set(name, chain.sql);
    } else {
      useQuery(chain.sql);
    }
  }
}

if (templates.size > 0) {
  for (const call of await scan("macro_invocation", `^(${[...templates.keys()].join("|")})$`)) {
    const name = call.text.slice(0, call.text.indexOf("!"));
    const tail = readChain(call.text, name.length);
    const prefix = templates.get(name);
    if (tail === undefined || tail.isTemplate || prefix === undefined) {
      failures.push(`${where(call)}: \`${name}!\` call has no literal tail to hash`);
    } else {
      useQuery(prefix + tail.sql);
    }
  }
}

const cacheFiles = (await readdir(CACHE_DIR)).filter((name) => name.endsWith(".json"));
for (const name of cacheFiles) {
  const hash = /^query-([0-9a-f]{64})\.json$/.exec(name)?.[1];
  if (hash === undefined) {
    failures.push(`${CACHE_DIR}/${name}: not a sqlx query file name`);
  } else if (!usedHashes.has(hash)) {
    failures.push(`${CACHE_DIR}/${name}: no sqlx macro reads this query`);
  }
}

if (failures.length > 0) {
  console.error(
    `${failures.join("\n")}\nRun \`cargo sqlx prepare --workspace\` against a database, or delete the stale file.`,
  );
  process.exit(1);
}
