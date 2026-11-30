# Interrupted add

On 2026-11-30 a subagent reproduced signals during `sharetree add` at `InakiLozano01/sharetree@6366ae9` on loop-mounted XFS (reflink=1) in a privileged Debian trixie container, git 2.47.3, 50,000-file repository.

- No signal handling existed in `src/`. SIGINT/SIGTERM after registration left the worktree registered (no index, or a partial checkout) and kept the `-b` branch. Rerunning failed with "already exists".
- pid-only delivery left an orphaned git that finished registration or checkout.
- Plain `git worktree add` rolled back its registration on group delivery, but also kept the `-b` branch.
- Side finding: with git 2.39, seeding is skipped because `check-attr --source` needs 2.40.

Tracked in [#38](https://github.com/InakiLozano01/sharetree/issues/38) and [#37](https://github.com/InakiLozano01/sharetree/issues/37).

2026-11-30, #37: the registration rollback in `src/add.rs` now deletes the branch `add -b` created, using `git update-ref -d` with the commit recorded right after registration. A moved branch, `-B` and pre-existing branches stay. The old `failed_checkout_…keeps_branch` test encoded the previous behaviour and was changed. These tests skip on the dev host and run under `reflink-test.sh`.
