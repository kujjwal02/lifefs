# Feature worktrees on the Mac, each with its own cargo target dir. See docs/engineering-standards.md.
#
# Cargo names a workspace crate's artifacts and fingerprints by the crate's path inside the
# workspace, not by the checkout's absolute path. Two checkouts of this repo that share a target
# dir therefore write the same `lifefs_core-<hash>` files, and cargo judges them fresh by the
# mtimes of the sources of whichever checkout builds next. A build then links another tree's
# rmeta, or skips a build script whose output belongs to another tree.

# Add a worktree at ../lifefs-wt/<name> on the branch (made from base when new), with its target dir at ../lifefs-wt-target/<name>.
worktree name branch base="HEAD":
    #!/usr/bin/env bash
    set -euo pipefail
    # The name becomes a path that worktree-remove deletes with rm -rf.
    [[ "{{ name }}" =~ ^[a-z0-9][a-z0-9-]*$ ]] || { echo "name must match [a-z0-9][a-z0-9-]*, got '{{ name }}'" >&2; exit 2; }
    main="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")"
    parent="$(dirname "$main")"
    dir="$parent/lifefs-wt/{{ name }}"
    git check-ref-format --branch "{{ branch }}" >/dev/null
    if git rev-parse --verify --quiet "refs/heads/{{ branch }}" >/dev/null; then
      git worktree add "$dir" "{{ branch }}"
    else
      git worktree add -b "{{ branch }}" "$dir" "{{ base }}"
    fi
    mkdir -p "$dir/.cargo"
    # The target dir goes in the config file, not CARGO_TARGET_DIR: sccache hashes every CARGO_*
    # variable, and a per-worktree value would stop dependencies hitting the shared cache.
    {
      echo '[build]'
      echo "target-dir = \"$parent/lifefs-wt-target/{{ name }}\""
      if command -v sccache >/dev/null; then echo 'rustc-wrapper = "sccache"'; fi
    } >"$dir/.cargo/config.toml"
    grep -qx '/.cargo/' "$main/.git/info/exclude" || echo '/.cargo/' >>"$main/.git/info/exclude"
    (cd "$dir" && bun install --frozen-lockfile >/dev/null)
    echo "$dir"

# Remove a worktree made by `just worktree`, with its target dir. Refuses a worktree with changes.
worktree-remove name:
    #!/usr/bin/env bash
    set -euo pipefail
    # The name becomes a path that worktree-remove deletes with rm -rf.
    [[ "{{ name }}" =~ ^[a-z0-9][a-z0-9-]*$ ]] || { echo "name must match [a-z0-9][a-z0-9-]*, got '{{ name }}'" >&2; exit 2; }
    main="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")"
    parent="$(dirname "$main")"
    git -C "$main" worktree remove "$parent/lifefs-wt/{{ name }}"
    rm -rf "$parent/lifefs-wt-target/{{ name }}"
    df -h "$parent" | tail -1

# List target dirs under ../lifefs-wt-target with their size and whether their worktree still exists.
worktree-targets:
    #!/usr/bin/env bash
    set -euo pipefail
    shopt -s nullglob
    main="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")"
    parent="$(dirname "$main")"
    for target in "$parent"/lifefs-wt-target/*; do
      name="$(basename "$target")"
      if [ -d "$parent/lifefs-wt/$name" ]; then state=live; else state=orphan; fi
      printf '%-8s %8s  %s\n' "$state" "$(du -sh "$target" | cut -f1)" "$name"
    done
