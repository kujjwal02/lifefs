# Architecture docs

The architecture is a model in code. Diagrams, the library list and the public docs site render
from it. A check fails when the model and the code disagree.

## Tools

| Need | Pick | Screened out |
|---|---|---|
| Diagram model | LikeC4: C4 model as code, `likec4 validate`. The site reads the model through the LikeC4 API, lays each view out with elkjs at build time, and renders it as static SVG with no client script | Mermaid: no shared model, each diagram drifts alone. D2: good looks, no model. Structurizr: C4 model, but Java tooling and dated output |
| Site generator | Fumadocs (`fumadocs-core` and `fumadocs-mdx`) on React Router in framework mode, prerendered to static HTML. Fumadocs supplies the content collections, the TOC and a static search index. React Router supplies routing and prerender. The layout is ours, themed with the app tokens. It builds and runs on Bun alone | Astro Starlight: its theme fights the app tokens, and every React view is an island with its own hydration rules. VitePress: Vue, while the app is React. Docusaurus: heavier and slower builds. MkDocs Material: Python, and its team moved to a successor. `fumadocs-ui`: a full theme to override. Rspress: smaller ecosystem |
| Hosted docs platforms | none | Mintlify, GitBook: content and design live on their platform, LikeC4 embeds are limited, paid for private sites. Read the Docs: dated theming |
| Hosting (deferred) | Local only for now. Cloudflare Workers static assets after the repo is published | GitHub Pages: no access control on a private site without a paid plan. Netlify, Vercel: password protection is a paid feature. Self-host on `afk-agents` with Caddy and Tailscale: free and private, but the link works only on your tailnet |

### Local

- `just docs` runs `react-router dev` with hot reload at `http://localhost:4321`. A save to a
  `.c4` file re-renders the views and reloads the page.
- `just docs-build` checks every link, then writes static HTML to `apps/docs-site/build/client`.
  `just docs-preview` serves that folder through the local Workers runtime.
- `docs/` stays the source. The site reads the files in place, so the repo and the site never hold
  two copies. A page has no front matter: its first level-one heading is its title.
- Every `.mdx` file in `apps/docs-site/content/` is published. A new concept page needs no list
  edit. `apps/docs-site/app/lib/site-pages.ts` lists the published pages outside that folder,
  each with the reason it is true now. A relative link to an unpublished file renders as plain
  text.

### Hosted (after the repo is published on GitHub)

The site runs locally only until then. Phase 0 still makes publishing a one-command step:

- `apps/docs-site/wrangler.jsonc` is committed with the Workers static assets config pointing at
  `build/client/`. It holds no account id or token; `wrangler login` supplies them at deploy time.
- The site is a fully static build: no server routes, no absolute local paths.
- `just check` runs `wrangler deploy --dry-run` on the built site, so the config stays valid
  without publishing anything.

When the repo goes public:

- `just docs-deploy` runs `wrangler deploy` with the built `build/client/` to Cloudflare Workers
  static assets on the owner's Cloudflare account and domain.
- Remove `docs/port/` first: it names paths in the private mrec repo. If any private page stays,
  put it behind Cloudflare Access.

## Layout

```text
apps/docs-site/
  content/                site pages, all published: the overview, views, concept pages
  app/                    routes, layout, search, the SVG view renderer
  app/lib/site-pages.ts   the published pages outside content/ and why each is true now
  architecture/           LikeC4 merges every .c4 file below this folder
    lifefs.c4             specification, owner, the lifefs system, checks, workspace views
    crates/<crate>.c4     one file per crate under crates/
    apps/<app>.c4         one file per app under apps/
    packages/<pkg>.c4     one file per package under packages/
    sources/<source>.c4   one file per source element
  generated/libraries.md  from cargo metadata and package.json
  scripts/check-links.ts  link check for every published page
```

## What `just arch-check` enforces

1. `likec4 validate` passes.
2. Every workspace crate and every package in `apps/` and `packages/` is an element in the model,
   and every element tagged `#crate` or `#package` exists in the workspace.
3. Every dependency edge between workspace crates (from `cargo metadata`) and between packages
   appears as a relation in the model. A model relation with no code edge fails too.
4. Every `SourceKind` variant has a source element. Every `AgentRunner` has an agent element.
5. `generated/libraries.md` matches a fresh generation: each direct dependency, its version, its
   licence, and the crates that use it.
6. Every link on a published page resolves, the site builds, and `wrangler deploy --dry-run`
   accepts the Workers config.

Relations the code cannot show (HTTP calls, native messaging, OAuth to Google) are tagged
`#runtime` and skipped by step 3.

The model and the site cover built code only. A plan stays in `docs/` for agents and is not
published. A feature adds its model elements, its view and its concept page in the change that
builds it.

## Model files

Each crate, app, package or source owns one model file, named after its folder:
`architecture/crates/store.c4` for `crates/store`. Parallel features add files and never edit a
shared one. The file holds:

- its elements inside `extend lifefs { ... }` in a `model` block, with tools only it uses;
- its outgoing relations, plus the relations into it from `owner` and `lifefs.check`;
- its view in a `views` block.

`lifefs.c4` holds the specification, including the element styles. LikeC4 applies a `style` rule
in a `views` block only to the views in that block, so styles go in the specification.

Elements are ordered by file path, then by position in the file. The view layout breaks ties
by that order, so a new file can shift node positions in the workspace views.

## Per feature

A feature is not done until:

- Its model file has its new elements and relations.
- A view shows its flow, from source to stored record to projection.
- A concept page explains it for a new user, with the view embedded. The concept page ends with
  a "Known limits" section: rare edge cases the feature handles by failing cleanly instead of
  solving them (see section 10 of `docs/review-guidelines.md`).
- `just arch-check` passes.

The review skill checks these on every change.

## Design

The site follows `docs/design.md`: same tokens, type and motion as the app. Run
`/impeccable audit apps/docs-site` before publishing.
