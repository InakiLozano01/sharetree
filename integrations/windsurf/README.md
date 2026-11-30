# Sharetree in Windsurf (Devin Desktop)

Status: unverified. The hooks path after the rename to Devin Desktop could not be confirmed.

- The [Cascade (legacy) worktrees page](https://docs.devin.ai/desktop/cascade/worktrees), read 2026-11-30 with no date or version, documents `post_setup_worktree` in `.windsurf/hooks.json`. It "is executed inside the new worktree directory", and `$ROOT_WORKSPACE_PATH` points to the original workspace. The snippet follows that format and passes `.`.
- The current [Cascade Hooks page](https://docs.devin.ai/desktop/cascade/hooks) says hooks are configured in `.devin/hooks.v1.json`. It shows a different format and does not mention `post_setup_worktree`. Check which file your installed version reads before relying on `.windsurf/hooks.json`.

## Install

Merge [`hooks.json`](hooks.json) into `.windsurf/hooks.json`. Create a worktree and look for the `sharetree: include:` line in the hook output (`show_output` is on).

See [setup-script](../setup-script/README.md) for what the script does.
