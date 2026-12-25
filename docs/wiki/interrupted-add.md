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
2026-11-30, #39: Windows console Ctrl+C and Ctrl+Break use the same flow (`SetConsoleCtrlHandler` in `src/interrupt.rs`). `SIGNAL`, `COMMITTED` and `exit_code` moved out of the Unix half, so both halves share one definition of the exit status: 128 plus 2 for Ctrl+C and 128 plus 21 (SIGBREAK) for Ctrl+Break. The handler ends the git child with `TerminateProcess` and calls `ExitProcess` on a second event or after Populated.
- Not covered: closing the console window (`CTRL_CLOSE_EVENT`), and git's own children. The console also sends the event to git and its children, which is why the handler only ends the direct child.
- `tests/interrupt_windows.rs` runs the binary in its own console (`CREATE_NEW_CONSOLE`). A helper process, the same test binary run with `SHARETREE_TEST_SEND_CTRL=<pid>:<event>`, attaches to that console and calls `GenerateConsoleCtrlEvent`, because Ctrl+C can't be aimed at one process group. The first CI run on the unchanged stub failed with exit `0xC000013A` (`STATUS_CONTROL_C_EXIT`) for all three tests.

2026-11-30, review fix round: a signal while git itself registers the worktree (`worktree add --no-checkout`) now deletes the `-b` branch `add` created. The start commit is resolved before registration (`CreatedBranch::planned`, which also refuses a branch that already exists), and the interrupted-registration path deletes the branch with `update-ref -d` and that commit as the expected old value, in the clone engine and the sparse git path. The tests put a `git` wrapper first on `PATH` that creates the branch and blocks, because the real registration is too short to signal reliably. The plain git fallback still keeps git's own behaviour.

2026-12-25, #27: a killed `add` (SIGKILL, power loss) is now finished by running the same command again (`src/pending.rs`, decision in [ADR 001](../adr/001-verified-git-checkout.md)). It covers the clone engine, the sparse git path, the plain `git worktree add` fallback and the volume seed. Tests in `tests/resume_add.rs` kill the whole process group at each pause.
- Not covered: `--overlay`, and a kill after the checkout but before a volume worktree's symlink exists. That worktree is complete; `git worktree list` shows its path.
- The reflink case was run on ext4 with a preloaded library that emulates `FICLONE` by copying. The Btrfs and XFS jobs in CI run it on real reflinks.
