# Sharetree in Cursor

Status: verified against [Cursor's worktrees page](https://cursor.com/docs/configuration/worktrees), read 2026-11-30. The page has no date. It ties the behaviour to Cursor 3.5 and later.

Cursor looks for `.cursor/worktrees.json` in the worktree, then in the project root. `setup-worktree-unix` takes precedence over `setup-worktree` on macOS and Linux. Its commands run in order "in the worktree", so the snippet passes `.`. The page uses `ROOT_WORKTREE_PATH` in its examples without defining it, so the snippet does not depend on it.

## Install

Merge [`worktrees.json`](worktrees.json) into `.cursor/worktrees.json` and keep any commands you already have in the array. `include` and `reshare` are Unix only, so there is no `setup-worktree-windows` entry.

See [setup-script](../setup-script/README.md) for what the script does.
