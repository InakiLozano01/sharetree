# implement-spec run for #36

On 2026-11-30 Iñaki asked for spec #36 to be implemented in parallel (implement-spec + chief-of-staff + swarm), with the main session only orchestrating.

- Integration branch `feat/agent-worktrees`, first commit `2a6b57b` (glossary and ADRs 009–011).
- Initial frontier: #37, #40, #42, #43, #44.
- 2026-11-30: one sonnet implementer per frontier ticket (#37, #40, #42 at high effort; #43, #44 at xhigh), each in a `sharetree add` worktree under `/home/ubuntu/vps/sharetree-wt/<N>` on branch `impl/<N>`, from `d3c98c0`. Shared brief kept outside the repo at `/tmp/claude-1001/sharetree-notes/implementer-brief.md`. macOS and Windows tickets verify through a throwaway draft PR into the integration branch, because CI runs only on `pull_request`.
- 2026-11-30: worktrees created with `sharetree add` on ext4 fell back to git (no reflinks on that disk).
