# Agent worktree surfaces

Researched on 2026-11-30 from vendor docs (sources listed in spec [#36](https://github.com/InakiLozano01/sharetree/issues/36)).

- Replace creation: Claude Code (`WorktreeCreate`/`WorktreeRemove` hooks), OpenCode (plugin strategy), Warp (tab config command).
- Setup script after their own `git worktree add`: Codex app, Cursor, Conductor, Paradev (ex-Superset), Zed, Windsurf/Devin Desktop, Sculptor, vibe-kanban.
- No hook: VS Code, Copilot CLI, Gemini CLI, Junie, Amp, Cline, Codex CLI.
- Read `.worktreeinclude` natively: Claude Code (only without a create hook), Codex app, Conductor, Cline.
- Claude Code 2.1.332 did not call `WorktreeRemove` for subagent worktrees (per git-coworktree's notes, 2026-11-28).
- Unverified: Codex app path variable, Windsurf hooks path after rename, vibe-kanban working directory, Codex CLI worktree path.
