// Fails when the LikeC4 model and the workspace disagree (docs/architecture-docs.md, steps 1 to 5).
// Step 6, the site build with link validation, runs in `just check-arch` after this script.
import { mkdir } from "node:fs/promises";
import path from "node:path";
import { $, Glob } from "bun";
import { z } from "zod";
import { renderLibraries } from "./arch-check/libraries";
import { loadWorkspace } from "./arch-check/workspace";
import type { MemberKind, WorkspaceMember } from "./arch-check/workspace";

const DOCS_SITE_DIR = "apps/docs-site";
const ARCHITECTURE_DIR = "architecture";
const LIBRARIES_PATH = "apps/docs-site/generated/libraries.md";
const MODEL_EXPORT_PATH = path.resolve(".scratch/arch-check/model.json");
const METADATA_KEY: Record<MemberKind, string> = { crate: "cargo", package: "npm" };

const modelElementSchema = z.object({
  id: z.string(),
  tags: z.array(z.string()).optional(),
  metadata: z.record(z.string(), z.union([z.string(), z.array(z.string())])).optional(),
});
const modelRelationSchema = z.object({
  source: z.object({ model: z.string() }),
  target: z.object({ model: z.string() }),
  tags: z.array(z.string()).optional(),
});
const modelExportSchema = z.array(
  z.object({
    projectId: z.string(),
    elements: z.record(z.string(), modelElementSchema),
    relations: z.record(z.string(), modelRelationSchema),
  }),
);
type ModelElement = z.infer<typeof modelElementSchema>;
interface Model {
  readonly elements: readonly ModelElement[];
  readonly relations: readonly z.infer<typeof modelRelationSchema>[];
}

const failures: string[] = [];
const fail = (message: string): void => {
  failures.push(message);
};

const isTagged = (tags: readonly string[] | undefined, tag: string): boolean =>
  tags?.includes(tag) ?? false;

function metadataOf(element: ModelElement, key: string): string | undefined {
  const value = element.metadata?.[key];
  return typeof value === "string" ? value : undefined;
}

async function validateModel(): Promise<void> {
  const validation = await $`bun x --bun likec4 validate --max-warnings 0 ${ARCHITECTURE_DIR}`
    .cwd(DOCS_SITE_DIR)
    .quiet()
    .nothrow();
  if (validation.exitCode !== 0) {
    fail(`likec4 validate failed:\n${validation.stderr.toString()}${validation.stdout.toString()}`);
  }
}

async function loadModel(): Promise<Model> {
  await mkdir(path.dirname(MODEL_EXPORT_PATH), { recursive: true });
  await $`bun x --bun likec4 export json --skip-layout -o ${MODEL_EXPORT_PATH} ${ARCHITECTURE_DIR}`
    .cwd(DOCS_SITE_DIR)
    .quiet();
  const projects = modelExportSchema.parse(JSON.parse(await Bun.file(MODEL_EXPORT_PATH).text()));
  const project = projects.find((candidate) => candidate.projectId === "lifefs");
  if (project === undefined) {
    throw new Error(`${MODEL_EXPORT_PATH}: no LikeC4 project named "lifefs"`);
  }
  return { elements: Object.values(project.elements), relations: Object.values(project.relations) };
}

function checkElement(element: ModelElement, kind: MemberKind, memberNames: Set<string>) {
  const name = metadataOf(element, METADATA_KEY[kind]);
  if (name === undefined) {
    fail(`model ${element.id}: a #${kind} element needs metadata \`${METADATA_KEY[kind]}\``);
    return undefined;
  }
  if (!memberNames.has(name)) {
    fail(
      `model ${element.id}: ${name} is not in the workspace. Remove the element or add the ${kind}.`,
    );
    return undefined;
  }
  return name;
}

/** Step 2. Returns the element id of each workspace member that the model holds. */
function checkElements(model: Model, members: readonly WorkspaceMember[]): Map<string, string> {
  const elementIdByMember = new Map<string, string>();
  const memberNames = new Set(members.map((member) => member.name));
  for (const element of model.elements) {
    for (const kind of ["crate", "package"] as const) {
      const name = isTagged(element.tags, kind)
        ? checkElement(element, kind, memberNames)
        : undefined;
      if (name !== undefined) {
        elementIdByMember.set(name, element.id);
      }
    }
  }
  for (const member of members) {
    const hasElement = model.elements.some(
      (element) =>
        isTagged(element.tags, member.kind) &&
        metadataOf(element, METADATA_KEY[member.kind]) === member.name,
    );
    if (!hasElement) {
      fail(`workspace ${member.kind} ${member.name} has no #${member.kind} element in the model`);
    }
  }
  return elementIdByMember;
}

/** Step 3, and the import graph for review. Code edges must equal the model's code relations. */
function checkEdges(
  model: Model,
  members: readonly WorkspaceMember[],
  elementIdByMember: Map<string, string>,
) {
  const memberElementIds = new Set(elementIdByMember.values());
  const codeEdges = new Set<string>();
  console.log("Import graph (dependent -> dependency):");
  for (const member of members) {
    for (const dependency of member.memberDependencies) {
      console.log(`  ${member.name} -> ${dependency}`);
      const from = elementIdByMember.get(member.name);
      const to = elementIdByMember.get(dependency);
      if (from !== undefined && to !== undefined) {
        codeEdges.add(`${from} -> ${to}`);
      }
    }
  }
  if (codeEdges.size === 0) {
    console.log("  (no edges between workspace crates or packages yet)");
  }
  const modelEdges = new Set(
    model.relations
      .filter((relation) => !isTagged(relation.tags, "runtime"))
      .filter(({ source }) => memberElementIds.has(source.model))
      .filter(({ target }) => memberElementIds.has(target.model))
      .map(({ source, target }) => `${source.model} -> ${target.model}`),
  );
  for (const edge of [...codeEdges].filter((codeEdge) => !modelEdges.has(codeEdge))) {
    fail(`code edge ${edge} has no relation in the model`);
  }
  for (const edge of [...modelEdges].filter((modelEdge) => !codeEdges.has(modelEdge))) {
    fail(`model relation ${edge} has no code edge. Tag it #runtime if the code cannot show it.`);
  }
}

async function rustSources(): Promise<{ file: string; text: string }[]> {
  const sources = [];
  for await (const file of new Glob("{crates,tools}/**/*.rs").scan(".")) {
    // The oracle's legacy crates are unchanged meeting-capture code, not lifefs sources or runners.
    if (file.startsWith("tools/oracle/legacy/")) {
      continue;
    }
    sources.push({ file, text: await Bun.file(file).text() });
  }
  return sources;
}

/** Step 4. Each `SourceKind` variant and each `AgentRunner` implementation has an element. */
async function checkSourcesAndAgents(model: Model): Promise<void> {
  const sources = await rustSources();
  const enumBody = sources
    .map(({ text }) => /enum\s+SourceKind\s*\{([^}]*)\}/.exec(text)?.[1])
    .find((body) => body !== undefined);
  if (enumBody === undefined) {
    console.log("Step 4 sources: skipped. No `enum SourceKind` exists in crates/ yet.");
  } else {
    const variants = [...enumBody.matchAll(/^\s*([A-Z]\w*)/gm)].map((match) => match[1]);
    const modelled = new Set(model.elements.map((element) => metadataOf(element, "sourceKind")));
    for (const variant of variants.filter((name) => !modelled.has(name))) {
      fail(`SourceKind::${String(variant)} has no #source element with metadata sourceKind`);
    }
  }
  const runners = sources.flatMap(({ text }) =>
    [...text.matchAll(/impl(?:<[^>]*>)?\s+AgentRunner\s+for\s+(\w+)/g)].map((match) => match[1]),
  );
  if (runners.length === 0) {
    console.log("Step 4 agents: skipped. No `impl AgentRunner for` exists in crates/ yet.");
  }
  const modelledRunners = new Set(
    model.elements.map((element) => metadataOf(element, "agentRunner")),
  );
  for (const runner of runners.filter((name) => !modelledRunners.has(name))) {
    fail(`AgentRunner ${String(runner)} has no #agent element with metadata agentRunner`);
  }
}

/** Step 5. Writes a fresh library list and fails when the committed one differed. */
async function checkLibraries(libraries: Parameters<typeof renderLibraries>[0]): Promise<void> {
  const fresh = renderLibraries(libraries);
  const file = Bun.file(LIBRARIES_PATH);
  const current = (await file.exists()) ? await file.text() : "";
  if (current !== fresh) {
    await Bun.write(LIBRARIES_PATH, fresh);
    fail(`${LIBRARIES_PATH} was stale. A fresh copy is written: review it and run again.`);
  }
}

await validateModel();
const [model, workspace] = await Promise.all([loadModel(), loadWorkspace()]);
workspace.problems.forEach(fail);
const elementIdByMember = checkElements(model, workspace.members);
checkEdges(model, workspace.members, elementIdByMember);
await checkSourcesAndAgents(model);
await checkLibraries(workspace.libraries);
console.log("Step 6 (link check and site build): runs next in `just check-arch`.");

if (failures.length > 0) {
  console.error(`Architecture check failed:\n- ${failures.join("\n- ")}`);
  process.exit(1);
}
console.log(
  `Architecture check passed: ${String(workspace.members.length)} workspace members, ` +
    `${String(model.elements.length)} model elements.`,
);
