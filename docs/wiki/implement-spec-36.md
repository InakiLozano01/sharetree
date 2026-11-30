# implement-spec run for #36

On 2026-11-30 Iñaki asked for spec #36 to be implemented in parallel (implement-spec + chief-of-staff + swarm), with the main session only orchestrating.

- Integration branch `feat/agent-worktrees`, first commit `2a6b57b` (glossary and ADRs 009–011).
- Initial frontier: #37, #40, #42, #43, #44.
- 2026-11-30: one sonnet implementer per frontier ticket (#37, #40, #42 at high effort; #43, #44 at xhigh), each in a `sharetree add` worktree under `/home/ubuntu/vps/sharetree-wt/<N>` on branch `impl/<N>`, from `d3c98c0`. Shared brief kept outside the repo at `/tmp/claude-1001/sharetree-notes/implementer-brief.md`. macOS and Windows tickets verify through a throwaway draft PR into the integration branch, because CI runs only on `pull_request`.
- 2026-11-30: worktrees created with `sharetree add` on ext4 fell back to git (no reflinks on that disk).
- 2026-11-30: #42 merged at `419a63d`; #37 merged at `6be1068`, with follow-up `db21fdb` making the sparse git path also delete its `-b` branch on rollback. Draft PR [#52](https://github.com/InakiLozano01/sharetree/pull/52) opened for the integration branch.
- 2026-11-30: comment-lint flagged three comments from #42 (`src/add.rs`, `tests/sparse.rs`) at `32b3d49`; left for the final review fix round.
- 2026-11-30: #44 (macOS reshare) merged at `0c52593`; its CI on macos-latest ran the reshare tests on APFS (run 46427615290). The implementer found that `cargo clippy --target aarch64-apple-darwin` works from the Linux host and caught a bug before CI; the brief now tells macOS tickets to run it.
- 2026-11-30: implementers commit with their own model's trailer (Sonnet 5.5) instead of the brief's Opus 5.5 line; left as is.
- 2026-11-30: #40 (include list) merged at `9eb4bb5`. Its implementer folded #42's sparse fallback and the include fallback into one staged git flow, and chose the include donor as `--from` or the invoking worktree rather than the clone donor (a volume seed holds no ignored files). Dispatched #41, #46, #48 from `9eb4bb5`.
- 2026-11-30: #48 (OpenCode and Warp adapters) built on `impl/48`. OpenCode 2.4.3 was exercised through a real `opencode serve` (create, list, dirty remove refused, forced remove). Warp could not be run here, so its adapter is marked unverified.
- 2026-11-30: one merger chained #48 (`b152c37`), #43 (`070d639`), #38 (`6429f6e`), #41 (`f8810e4`), #47 (`2a1d9e9`). Git merged #38 and #43 cleanly, but the macOS directory-clone loop never checked for interruption; fix `0047ecf` adds the check (compile-checked for macOS only).
- 2026-11-30: #41 could not make the T3 script call `sharetree include` in its git fallback, because that branch runs only when sharetree is absent; `sharetree add` already places included files in its own fallback, and a test runs the T3 script to prove it.
- 2026-11-30: #43's directory clone only qualifies directories with no tracked file under `--min-size`, so it rarely triggers in real repositories; queued for the final review fix round.
- 2026-11-30: dispatched the last tickets #39, #45, #49 from `2a1d9e9`.
- Friction seen across implementers: `gh issue view`/`gh pr view`/`gh pr edit` fail on the Projects-classic deprecation (use REST); the reflink image lacked `jq` (added); integration moving during work forced repeated merges.
- 2026-11-30: #45 (`setup git-hook`) merged at `3bf26e6`, #49 (setup-script snippets) at `d459d27`. #49 reshares in the foreground because #45 did not exist yet when it was written; queued for the fix round together with skipping the hook's second include and reshare when `sharetree add` itself runs it.
- 2026-11-30: three agents (#49, the retro, #39) died on HTTP 403 "T3 account or model unavailable" from the model proxy; each retry succeeded. #39's work survived on its branch and a fresh agent continued it.
- 2026-11-30: #39 merged at `01e8980`; all 13 tickets on the integration branch. PR #52 CI on that SHA: every job green except comment-lint (#42's three comments).
- 2026-11-30: Iñaki ruled that nothing runs on his VPSes (no cargo, docker or test runs); verification moved entirely to GitHub CI. Before that, agents had run full suites and docker reflink tests on the host, often concurrently.
- 2026-11-30: two-axis review (standards, spec) of `01e8980`. Main spec findings: the hook fallback switched to the staged flow when a `.worktreeinclude` existed, breaking the plain-git promise; a signal during git's own registration could leave the `-b` branch; the summary printed before include, warm and the hook; the git hook re-ran include and reshare inside `sharetree add`. Standards: duplicated fallback code in `src/add.rs`, duplicated index locking. One fix agent got the list on branch `impl/review`, verified only by CI.
