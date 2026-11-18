// Fails when a hand-written file passes the line cap for its kind (docs/engineering-standards.md).
// `--near` lists files at 85% of their cap or more instead, for review.
import { $ } from "bun";

const NEAR_CAP_RATIO = 0.85;
const isNearMode = process.argv.includes("--near");

interface Cap {
  readonly kind: string;
  readonly matches: (path: string) => boolean;
  readonly maxLines: number;
}

const CAPS: readonly Cap[] = [
  { kind: "Rust", matches: (path) => path.endsWith(".rs"), maxLines: 400 },
  { kind: "TypeScript", matches: (path) => /\.tsx?$/.test(path), maxLines: 300 },
  { kind: "CSS", matches: (path) => path.endsWith(".css"), maxLines: 300 },
  { kind: "SQL migration", matches: (path) => path.endsWith(".sql"), maxLines: 200 },
  {
    kind: "docs markdown",
    matches: (path) => path.startsWith("docs/") && path.endsWith(".md"),
    maxLines: 600,
  },
];

// Generated files are exempt by path. A hand-written file needs a reason on its line.
const EXEMPT: readonly { readonly pattern: RegExp; readonly reason: string }[] = [
  { pattern: /(^|\/)gen\//, reason: "generated code" },
  { pattern: /(^|\/)openapi\.json$/, reason: "generated contract" },
  { pattern: /\.lock$|(^|\/)bun\.lock$/, reason: "lockfile" },
  {
    pattern: /^tools\/oracle\/legacy\//,
    reason: "unchanged meeting-capture code the parity oracle runs as the legacy engine",
  },
  {
    pattern: /^docs\/port\/(meeting-capture|mrec)-spec\.md$/,
    reason: "port reference specs; removed before the public release",
  },
];

const listing = await $`git ls-files --cached --others --exclude-standard`.text();
const failures: string[] = [];
const nearCap: string[] = [];

for (const path of listing.split("\n").filter((line) => line !== "")) {
  const cap = CAPS.find((candidate) => candidate.matches(path));
  if (cap === undefined || EXEMPT.some((exempt) => exempt.pattern.test(path))) {
    continue;
  }
  const file = Bun.file(path);
  if (!(await file.exists())) {
    continue;
  }
  const lineCount = (await file.text()).split("\n").length - 1;
  if (lineCount > cap.maxLines) {
    failures.push(
      `${path}: ${String(lineCount)} lines, ${cap.kind} cap is ${String(cap.maxLines)}`,
    );
  } else if (lineCount >= cap.maxLines * NEAR_CAP_RATIO) {
    nearCap.push(`${path}: ${String(lineCount)} of ${String(cap.maxLines)} lines`);
  }
}

if (isNearMode) {
  console.log(
    nearCap.length > 0 ? `Near the size cap:\n${nearCap.join("\n")}` : "No file near its cap.",
  );
}

if (failures.length > 0) {
  console.error(`File size cap exceeded:\n${failures.join("\n")}`);
  process.exit(1);
}
