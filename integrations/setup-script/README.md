# Sharetree as a setup script

Eight coding agents make their own worktree with `git worktree add` and then run a setup script you configure: the Codex app, Cursor, Conductor, Paradev, Zed, Windsurf (Devin Desktop), Sculptor and vibe-kanban. They give sharetree no hook to replace creation. Their snippets run `sharetree include` and then `sharetree reshare` in the new worktree. `include` places the ignored files listed in `.worktreeinclude`. `reshare` shares the tracked files git just wrote with a donor worktree, so the worktree gets back the disk blocks that plain git did not share.

Each snippet calls `sharetree-setup.sh` in this directory. The script changes into the worktree path it is given (default `.`) and then:

- exits 0 with a notice when `sharetree` is not on the `PATH`, so a committed config does not fail for teammates without it;
- exits 0 with a notice when that directory is the main worktree, because `include` has no donor there. This covers an agent that runs the script in the repository root, and Sculptor's clone and in-place modes;
- runs `sharetree include .` and then `sharetree reshare`, and fails if `include` fails, or on macOS if `reshare` does.

Unix only: `include` is Unix only and `reshare` runs on Linux and macOS. An agent that already applies `.worktreeinclude` itself (Codex app, Conductor) is unaffected, because `include` never overwrites an existing file.

`reshare` runs like the [git hook](../../README.md#sharetree-setup-git-hook-agents-with-no-worktree-hook) runs it: in the background on Linux, so setup does not wait for it, with its output in `sharetree-reshare.log` in the worktree's git directory (`git rev-parse --absolute-git-dir`), and in the foreground on macOS, so the swap finishes before anyone writes there. `sharetree setup git-hook` is the alternative for repositories where an agent's setup step is not configurable. This directory does not use it.

## Install

1. Put `sharetree` on the `PATH` of the shell the agent runs setup in.
2. Replace `/ABSOLUTE/PATH/TO/sharetree` in the agent's snippet with the path of this checkout, or copy `sharetree-setup.sh` into your repository and point the snippet at the copy.
3. Create a worktree in the agent and check it with `sharetree ls`.

## Agents and their status

"Verified" means the config location, schema and path variable in the snippet match the vendor's own documentation as read on 2026-11-30. No agent was run here, so no snippet has been exercised inside its app. A sharetree test runs each snippet's command, with the path variable set the way the docs describe, against a real worktree. "Unverified" names the detail that the vendor's documentation does not confirm.

| Agent | Where it goes | Status |
| --- | --- | --- |
| [Codex app](../codex/README.md) | `.codex/environments/environment.toml` | Unverified: schema and `CODEX_WORKTREE_PATH` |
| [Cursor](../cursor/README.md) | `.cursor/worktrees.json` | Verified |
| [Conductor](../conductor/README.md) | Settings, Scripts tab | Verified |
| [Paradev](../paradev/README.md) | `.paradev/config.json` | Verified |
| [Zed](../zed/README.md) | `.zed/tasks.json` | Verified |
| [Windsurf / Devin Desktop](../windsurf/README.md) | `.windsurf/hooks.json` | Unverified: hooks path after the rename |
| [Sculptor](../sculptor/README.md) | Settings, Repositories | Verified location, unverified working directory |
| [vibe-kanban](../vibe-kanban/README.md) | Settings, Repositories | Unverified: working directory |
