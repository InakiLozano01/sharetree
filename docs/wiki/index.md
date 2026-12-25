# sharetree wiki

A dated record of decisions, findings and friction from agent sessions. Pages describe what was true on the date or commit they cite, not the present.

## Decisions
- [agent-worktrees-design](agent-worktrees-design.md): decisions behind spec #36 (include list, interruption, sparse, macOS, git hook, agent adapters).

## Findings
- [interrupted-add](interrupted-add.md): what a signal during `sharetree add` left behind, reproduced 2026-11-30.
- [agent-worktree-surfaces](agent-worktree-surfaces.md): which coding agents let sharetree replace or follow worktree creation.
- [include-module](include-module.md): how `src/include.rs` selects and places entries, for tickets #40 and #41.
- [add-phases](add-phases.md): which path `sharetree add` takes and where include, warm, the hook and the summary run.
- [open-issues-2026-12-25](open-issues-2026-12-25.md): which open issues were already done, and what was added.

## Environment
- [dev-host](dev-host.md): the VPS toolchain and how reflink tests run there.

## Runs
- [retro-implement-spec-36](retro-implement-spec-36.md): environment frictions found in the first wave and what was changed.
- [implement-spec-36](implement-spec-36.md): the parallel implementation run of spec #36.
