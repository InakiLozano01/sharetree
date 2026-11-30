# Sharetree in Zed

Status: verified against Zed's [parallel agents](https://zed.dev/docs/parallel-agents) and [tasks](https://zed.dev/docs/tasks) pages, read 2026-11-30. The pages state no version and do not say which release added the hook.

A task whose `hooks` list holds `create_worktree` runs after Zed creates a linked worktree, from the CLI or the worktree picker. Zed sets `ZED_WORKTREE_ROOT` to the new worktree and `ZED_MAIN_GIT_WORKTREE` to the original repository. The pages give no working directory for hook tasks, so the snippet passes `ZED_WORKTREE_ROOT` as an argument.

## Install

Merge the task in [`tasks.json`](tasks.json) into `.zed/tasks.json` in the project, or into `~/.config/zed/tasks.json` for every project.

See [setup-script](../setup-script/README.md) for what the script does.
