# Include module

Added for ticket #40 on 2026-11-30, in `src/include.rs`. Ticket #41 (`sharetree include <path>`) reuses it unchanged.

- `include::apply(donor, dest, min_size, &mut Report)` reads `<donor>/.worktreeinclude`, places each listed and ignored entry into `dest`, and returns at the first failure. The `Report` keeps what was placed so far. `Report::announce` prints the notices.
- Selection uses two `git ls-files --others --ignored --directory` runs: one with `--exclude-from=.worktreeinclude`, one with `--exclude-standard`. An entry is listed and ignored when it, or a parent directory, is in the second set. A listed directory that is not wholly ignored is expanded one level at a time.
- A leftover `.<name>.sharetree-include` from an interrupted run is removed before the entry is staged again, so a rerun needs no extra cleanup code.
- Existing destinations are skipped, so reruns place only what is missing. The check runs again just before the rename, but the rename itself can still replace an empty directory created in between.
- `add` runs it in two places: the clone engine (after checkout, before `--warm` and the hook) and the plain-git fallback. The fallback runs `git worktree add --no-checkout`, `git reset --hard`, include, then the hook, so the hook sees included files on ext4 and tmpfs. It does this only when the donor has a `.worktreeinclude`.
- The donor for include is `--from`, else the worktree `add` runs in. It is not the clone donor, because the volume seed holds no ignored files.
- Friction: `gh issue view` fails on this host (classic Projects GraphQL deprecation). Use `gh api repos/InakiLozano01/sharetree/issues/<N>`.
- #41 added `include::run`, the `sharetree include [--from <wt>] [--min-size N] <path>` command. Donor: `--from`, else the current worktree when it is not `<path>`, else the repository's main worktree. It checks that `<path>` is a worktree root of the same repository, then calls `apply` and `announce`. A failure exits 1, unlike `add`, which only warns. A rerun still prints `skipped <entry> (destination already exists)` for each entry, and no copied/cloned line. On Windows `cli.rs` returns an error.
