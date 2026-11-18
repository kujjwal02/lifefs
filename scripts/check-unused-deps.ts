// Runs cargo-shear and fails on any finding except unused workspace dependencies. The root
// manifest lists the union of both predecessor apps' dependencies on purpose, so port worktrees
// never edit it (docs/port/method.md). Crate-level unused dependencies still fail.
import { $ } from "bun";
import { z } from "zod";

const ALLOWED_CODES = new Set(["shear/unused_workspace_dependency"]);

const reportSchema = z.object({
  findings: z.array(z.object({ code: z.string(), message: z.string(), file: z.string() })),
});

const output = await $`cargo shear --format json`.nothrow().quiet().text();
const report = reportSchema.parse(JSON.parse(output));
const failures = report.findings.filter((finding) => !ALLOWED_CODES.has(finding.code));

if (failures.length > 0) {
  console.error(failures.map((finding) => `${finding.file}: ${finding.message}`).join("\n"));
  process.exit(1);
}
