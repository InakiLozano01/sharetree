# Interrupted add

On 2026-11-30 a subagent reproduced signals during `sharetree add` at `InakiLozano01/sharetree@6366ae9` on loop-mounted XFS (reflink=1) in a privileged Debian trixie container, git 2.47.3, 50,000-file repository.

- No signal handling existed in `src/`. SIGINT/SIGTERM after registration left the worktree registered (no index, or a partial checkout) and kept the `-b` branch. Rerunning failed with "already exists".
- pid-only delivery left an orphaned git that finished registration or checkout.
- Plain `git worktree add` rolled back its registration on group delivery, but also kept the `-b` branch.
- Side finding: with git 2.39, seeding is skipped because `check-attr --source` needs 2.40.

Tracked in [#38](https://github.com/InakiLozano01/sharetree/issues/38) and [#37](https://github.com/InakiLozano01/sharetree/issues/37).

2026-11-30, #37: the registration rollback in `src/add.rs` now deletes the branch `add -b` created, using `git update-ref -d` with the commit recorded right after registration. A moved branch, `-B` and pre-existing branches stay. The old `failed_checkout_…keeps_branch` test encoded the previous behaviour and was changed. These tests skip on the dev host and run under `reflink-test.sh`.

2026-11-30, #38: on Unix `sharetree add` now handles SIGINT, SIGTERM, SIGHUP, SIGQUIT and SIGPIPE between registration and a finished checkout (`src/interrupt.rs`, used by the clone engine and by the sparse git path). A handler flags the signal and sends SIGTERM to the git child sharetree is waiting for, so pid-only delivery leaves no orphan. The main thread then runs the #37 rollback and exits with 128 plus the signal number. A second signal calls `_exit` at once. After Populated a signal stops the running hook and exits, keeping the worktree.
- Not covered: a signal while git itself is registering (per the reproduction above, git removes its own registration but keeps the `-b` branch it created just before), the plain `git worktree add` fallback, and `--overlay`.
- `SHARETREE_TEST_PAUSE=registered|cloning|checkout` makes `add` print `sharetree: paused at <phase>` and wait for a signal. `cloning` exists only in the clone engine. Tests in `tests/interrupt.rs` use it, plus a blocking smudge filter for a running checkout and a blocking `post-checkout` hook for the keep case.
- #39 ports the handler: the non-Unix half of `src/interrupt.rs` has the four functions to implement (`begin`, `commit`, `exit_code`, `status`). `Interrupted` already carries the exit code.
