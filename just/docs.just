# Docs site and architecture check. See docs/architecture-docs.md.
# Site tools run as `bun x --bun`, which uses the `bun` binary itself, never a separate `bunx`.

docs_site := "apps/docs-site"

# Serve the docs site with hot reload at http://localhost:4321.
docs:
    cd {{ docs_site }} && bun x --bun react-router dev

# Check the links of every published page, then build the static site into apps/docs-site/build/client.
docs-build:
    cd {{ docs_site }} && bun scripts/check-links.ts
    cd {{ docs_site }} && bun x --bun react-router build

# Serve the built site through the local Workers runtime at http://localhost:8787.
docs-preview: docs-build
    cd {{ docs_site }} && bun x --bun wrangler dev

# Publish the built site to Cloudflare Workers. Needs `wrangler login` first.
docs-deploy: docs-build
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -e docs/port ]; then
      echo "docs-deploy refused: docs/port/ names paths in the private mrec repo. Remove it first." >&2
      exit 1
    fi
    cd {{ docs_site }} && bun x --bun wrangler deploy

alias arch-check := check-arch

# Model matches the workspace, the site builds with valid links, the Workers config is valid.
check-arch:
    bun scripts/arch-check.ts
    just docs-build
    cd {{ docs_site }} && bun x --bun wrangler deploy --dry-run
