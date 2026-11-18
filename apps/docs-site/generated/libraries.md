# Libraries

Each direct dependency of a workspace crate or package, its version, its licence, and the
members that use it. `just check-arch` writes this page from `cargo metadata` and the
`package.json` files. Do not edit it by hand.

## Rust crates

| Crate | Version | Licence | Used by |
|---|---|---|---|
| `serde` | 1.0.229 | MIT OR Apache-2.0 | `lifefs-telemetry` |
| `serde_json` | 1.0.154 | MIT OR Apache-2.0 | `lifefs-telemetry` |

## TypeScript packages

| Package | Version | Licence | Used by |
|---|---|---|---|
| `@ast-grep/cli` | 0.51.3 | MIT | `lifefs` |
| `@biomejs/biome` | 2.6.8 | MIT OR Apache-2.0 | `lifefs` |
| `@eslint/js` | 9.39.5 | MIT | `lifefs` |
| `@fontsource-variable/newsreader` | 5.3.0 | OFL-1.1 | `@lifefs/docs-site` |
| `@react-router/dev` | 8.5.1 | MIT | `@lifefs/docs-site` |
| `@tabler/icons-react` | 3.52.0 | MIT | `@lifefs/docs-site`, `@lifefs/ui` |
| `@tailwindcss/vite` | 4.3.5 | MIT | `@lifefs/docs-site` |
| `@types/bun` | 1.4.4 | MIT | `lifefs` |
| `@types/mdast` | 4.0.4 | MIT | `@lifefs/docs-site` |
| `@types/mdx` | 2.0.14 | MIT | `@lifefs/docs-site` |
| `@types/react` | 19.3.0 | MIT | `@lifefs/docs-site`, `@lifefs/ui` |
| `@types/react-dom` | 19.3.0 | MIT | `@lifefs/docs-site`, `@lifefs/ui` |
| `class-variance-authority` | 0.7.1 | Apache-2.0 | `@lifefs/ui` |
| `clsx` | 2.1.1 | MIT | `@lifefs/ui` |
| `elkjs` | 0.12.1 | EPL-2.0 OR GPL-3.0-or-later | `@lifefs/docs-site` |
| `eslint` | 9.39.5 | MIT | `lifefs` |
| `eslint-plugin-jsx-a11y` | 6.10.2 | MIT | `lifefs` |
| `eslint-plugin-react-hooks` | 7.1.1 | MIT | `lifefs` |
| `fumadocs-core` | 16.19.4 | MIT | `@lifefs/docs-site` |
| `fumadocs-mdx` | 15.6.3 | MIT | `@lifefs/docs-site` |
| `globals` | 16.5.0 | MIT | `lifefs` |
| `isbot` | 5.2.3 | Unlicense | `@lifefs/docs-site` |
| `likec4` | 1.61.0 | MIT | `@lifefs/docs-site` |
| `mdast-util-mdx` | 3.0.0 | MIT | `@lifefs/docs-site` |
| `mdast-util-to-string` | 4.0.0 | MIT | `@lifefs/docs-site` |
| `motion` | 12.43.0 | MIT | `@lifefs/docs-site`, `@lifefs/ui` |
| `next-validate-link` | 1.6.7 | MIT | `@lifefs/docs-site` |
| `radix-ui` | 1.8.1 | MIT | `@lifefs/ui` |
| `react` | 19.3.1 | MIT | `@lifefs/docs-site`, `@lifefs/ui` |
| `react-dom` | 19.3.1 | MIT | `@lifefs/docs-site`, `@lifefs/ui` |
| `react-router` | 8.5.1 | MIT | `@lifefs/docs-site` |
| `tailwind-merge` | 3.7.0 | MIT | `@lifefs/ui` |
| `tailwindcss` | 4.3.5 | MIT | `@lifefs/docs-site`, `@lifefs/ui` |
| `typescript` | 5.9.3 | Apache-2.0 | `@lifefs/docs-site`, `lifefs` |
| `typescript-eslint` | 8.73.0 | MIT | `lifefs` |
| `vite` | 8.3.8 | MIT | `@lifefs/docs-site` |
| `wrangler` | 4.164.0 | MIT OR Apache-2.0 | `@lifefs/docs-site` |
| `zod` | 4.6.7 | MIT | `@lifefs/docs-site`, `lifefs` |
