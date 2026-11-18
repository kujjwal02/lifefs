# Run a command for a worktree on afk-agents, with its own target dir and database.
[positional-arguments]
vm worktree *command:
    scripts/vm.sh "$@"

# Delete VM build folders and databases of worktrees that no longer exist on the Mac.
vm-clean:
    #!/usr/bin/env bash
    set -euo pipefail
    keep=$(git worktree list --porcelain | awk '/^worktree/{print $2}' | xargs -n1 basename | tr -c 'a-z0-9\n' '_' | paste -sd' ' -)
    ssh afk-agents "cd ~/lifefs-wt-target 2>/dev/null && for d in *; do case \" $keep \" in *\" \$d \"*) ;; *) rm -rf \"\$d\" ~/lifefs-wt/\"\$d\"; docker exec lifefs-dev-postgres-1 dropdb -U lifefs --if-exists --force \"lifefs_\$d\";; esac; done; df -h / | tail -1"
