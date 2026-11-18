// Reads the workspace for the architecture check: members, the edges between them, and the
// direct third-party libraries each member uses.
import path from "node:path";
import { $, Glob } from "bun";
import { z } from "zod";

const cargoMetadataSchema = z.object({
  workspace_members: z.array(z.string()),
  packages: z.array(
    z.object({
      id: z.string(),
      name: z.string(),
      version: z.string(),
      license: z.string().nullable(),
    }),
  ),
  resolve: z.object({
    nodes: z.array(z.object({ id: z.string(), deps: z.array(z.object({ pkg: z.string() })) })),
  }),
});

const packageJsonSchema = z.object({
  name: z.string(),
  version: z.string().optional(),
  license: z.union([z.string(), z.object({ type: z.string() })]).optional(),
  dependencies: z.record(z.string(), z.string()).optional(),
  devDependencies: z.record(z.string(), z.string()).optional(),
});
type PackageJson = z.infer<typeof packageJsonSchema>;

export type MemberKind = "crate" | "package";

export interface WorkspaceMember {
  readonly kind: MemberKind;
  readonly name: string;
  /** Names of other workspace members this member depends on. */
  readonly memberDependencies: readonly string[];
}

/** A direct third-party dependency and the workspace members that use it. */
export interface Library {
  readonly kind: MemberKind;
  readonly name: string;
  readonly version: string;
  readonly licence: string;
  readonly users: Set<string>;
}

export interface Workspace {
  readonly members: readonly WorkspaceMember[];
  readonly libraries: readonly Library[];
  readonly problems: readonly string[];
}

type LibraryIndex = Map<string, Library>;

function addLibrary(libraries: LibraryIndex, library: Omit<Library, "users">, user: string) {
  const key = `${library.kind}:${library.name}@${library.version}`;
  const known = libraries.get(key) ?? { ...library, users: new Set<string>() };
  known.users.add(user);
  libraries.set(key, known);
}

// `cargo metadata` with dependencies, so each direct dependency has its resolved version and
// licence. The workspace members are the same set that `--no-deps` lists.
async function loadCrates(libraries: LibraryIndex): Promise<WorkspaceMember[]> {
  const metadata = cargoMetadataSchema.parse(
    JSON.parse(await $`cargo metadata --format-version 1 --locked`.quiet().text()),
  );
  const packagesById = new Map(metadata.packages.map((crate) => [crate.id, crate]));
  const memberIds = new Set(metadata.workspace_members);
  return metadata.resolve.nodes
    .filter((node) => memberIds.has(node.id))
    .map((node) => {
      const name = packagesById.get(node.id)?.name ?? node.id;
      const memberDependencies: string[] = [];
      for (const { pkg } of node.deps) {
        const dependency = packagesById.get(pkg);
        if (dependency === undefined) {
          continue;
        }
        if (memberIds.has(pkg)) {
          memberDependencies.push(dependency.name);
        } else {
          const licence = dependency.license ?? "unknown";
          addLibrary(libraries, { kind: "crate", ...dependency, licence }, name);
        }
      }
      return { kind: "crate", name, memberDependencies };
    });
}

async function readPackageJson(file: string): Promise<PackageJson> {
  return packageJsonSchema.parse(JSON.parse(await Bun.file(file).text()));
}

// Bun's isolated linker puts a package's dependencies in its own node_modules first.
async function installedPackage(name: string, fromDir: string): Promise<PackageJson | undefined> {
  for (const dir of [fromDir, "."]) {
    const file = path.join(dir, "node_modules", name, "package.json");
    if (await Bun.file(file).exists()) {
      return readPackageJson(file);
    }
  }
  return undefined;
}

async function readManifests() {
  const files = ["package.json"];
  for await (const file of new Glob("{apps,packages}/*/package.json").scan(".")) {
    files.push(file);
  }
  return Promise.all(files.map(async (file) => ({ file, json: await readPackageJson(file) })));
}

async function loadPackages(libraries: LibraryIndex, problems: string[]) {
  const manifests = await readManifests();
  const isMember = (file: string) => file !== "package.json";
  const memberNames = new Set(
    manifests.filter(({ file }) => isMember(file)).map(({ json }) => json.name),
  );
  const members: WorkspaceMember[] = [];
  for (const { file, json } of manifests) {
    const dependencyNames = Object.keys({ ...json.dependencies, ...json.devDependencies });
    for (const name of dependencyNames.filter((dependency) => !memberNames.has(dependency))) {
      const installed = await installedPackage(name, path.dirname(file));
      if (installed?.version === undefined) {
        problems.push(`${file}: ${name} is not installed. Run \`bun install\`.`);
        continue;
      }
      const { license } = installed;
      const licence = (typeof license === "object" ? license.type : license) ?? "unknown";
      const library = { kind: "package", name, version: installed.version, licence } as const;
      addLibrary(libraries, library, json.name);
    }
    if (isMember(file)) {
      const memberDependencies = dependencyNames.filter((dependency) =>
        memberNames.has(dependency),
      );
      members.push({ kind: "package", name: json.name, memberDependencies });
    }
  }
  return members;
}

export async function loadWorkspace(): Promise<Workspace> {
  const libraries: LibraryIndex = new Map();
  const problems: string[] = [];
  const crates = await loadCrates(libraries);
  const packages = await loadPackages(libraries, problems);
  return { members: [...crates, ...packages], libraries: [...libraries.values()], problems };
}
