// Renders the library list for the docs site from the workspace's direct dependencies.
import type { Library, MemberKind } from "./workspace";

const SECTION_TITLE: Record<MemberKind, string> = {
  crate: "Rust crates",
  package: "TypeScript packages",
};

const escapeCell = (text: string): string => text.replaceAll("|", "\\|");

function renderSection(kind: MemberKind, libraries: readonly Library[]): string[] {
  const rows = libraries
    .filter((library) => library.kind === kind)
    .toSorted((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))
    .map((library) => {
      const users = [...library.users].toSorted().map((user) => `\`${user}\``);
      const cells = [`\`${library.name}\``, library.version, library.licence, users.join(", ")];
      return `| ${cells.map(escapeCell).join(" | ")} |`;
    });
  const header = kind === "crate" ? "Crate" : "Package";
  return [
    `## ${SECTION_TITLE[kind]}`,
    "",
    `| ${header} | Version | Licence | Used by |`,
    "|---|---|---|---|",
    ...rows,
    "",
  ];
}

export function renderLibraries(libraries: readonly Library[]): string {
  return [
    "# Libraries",
    "",
    "Each direct dependency of a workspace crate or package, its version, its licence, and the",
    "members that use it. `just check-arch` writes this page from `cargo metadata` and the",
    "`package.json` files. Do not edit it by hand.",
    "",
    ...renderSection("crate", libraries),
    ...renderSection("package", libraries),
  ].join("\n");
}
