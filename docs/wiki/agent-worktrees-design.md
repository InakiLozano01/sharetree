# Agent worktrees design

On 2026-11-30, after auditing dwisiswant0/git-coworktree, Iñaki decided in a grilling session to implement everything that improves sharetree for agents. Sources: spec [#36](https://github.com/InakiLozano01/sharetree/issues/36), tickets #37–#49, ADRs 009–011 at `InakiLozano01/sharetree@2a6b57b`.

- The **Include list** (`.worktreeinclude`) is separate from `--warm`. It may place `.env*` and copies where it can't clone (ADR-009). `--warm` keeps the ADR-005 vetoes.
- Include and warm run before `post-checkout`.
- `sharetree include <path>` is idempotent; the T3 script gets included files in its git fallback because `sharetree add` places them itself (#40); the script cannot call `include` when `sharetree` is absent.
- A signal before the checkout finishes rolls back registration and the `-b` branch; after it, the worktree is kept. Windows console events too.
- `add --sparse <dir>...` so sparse worktrees still share blocks.
- macOS: whole-directory clones only for directories holding exactly the planned files; macOS reshare by verified atomic swap (ADR-011).
- Agents are adapted by surface (ADR-010); per-repo `post-checkout` hook for agents with none; no global `core.hooksPath`, no `git` wrapper.
- Kept: plain fallback when `post-index-change` or `reference-transaction` hooks exist.
- Iñaki asked for compatibility with all popular agents, CLIs and clients; see [agent-worktree-surfaces](agent-worktree-surfaces.md).
