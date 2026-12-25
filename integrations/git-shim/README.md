# Sharetree behind a plain `git worktree add`

Some agents and orchestrators call `git worktree add` themselves and offer no way to replace it. This directory holds a `git` script for them. Placed first on the `PATH` of that one service, it turns `git worktree add` into `git sharetree add` and passes every other command to the real git unchanged.

Git reads its own global options, so `git -C <repo> -c <name>=<value> worktree add <path> <ref>` runs sharetree in `<repo>` with that configuration. `--config-env`, `--no-pager` and the rest work the same way. With `--git-dir` or `--work-tree`, `sharetree add` keeps git's exact behavior: it says that `GIT_DIR` or `GIT_WORK_TREE` is set and runs plain `git worktree add`, so those worktrees do not share blocks. Prefer `-C`.

The script removes its own directory from the `PATH` of the sharetree it starts, so sharetree and its hooks call the real git. If `git-sharetree` is not on the `PATH`, `worktree add` runs plain git. It sets `SHARETREE_NO_PROMPT=1` unless the variable is already set, because an agent cannot answer a question.

## Install

1. Install `sharetree` and `git-sharetree` ([instructions](../../README.md#install)).
2. Copy `git` from this directory into a directory that holds nothing else, for example `~/.local/share/sharetree/git-shim`, and keep it executable.
3. Put that directory first on the `PATH` of the agent's service, not of your login shell. For a systemd user service:

   ```ini
   [Service]
   Environment=PATH=%h/.local/share/sharetree/git-shim:%h/.local/bin:/usr/local/bin:/usr/bin:/bin
   ```

4. Restart the service and check one worktree. The output of `git -C <repo> worktree add --detach <path>` must include lines that start with `sharetree:`.

Unix only. A program that calls git by its absolute path does not go through the script. For those, use [`sharetree setup git-hook`](../../README.md#sharetree-setup-git-hook-agents-with-no-worktree-hook).

## Status

Verified by `tests/git_shim.rs`, which runs the script with `dash` or whatever `/bin/sh` is on the test machine.
