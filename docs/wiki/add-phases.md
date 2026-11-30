# Phases of `sharetree add`

Dated 2026-11-30, true at `InakiLozano01/sharetree@fae9fe409` on branch `impl/review` (fix round after the two-axis review of spec #36). Read it with `src/add.rs`: `dispatch` chooses the path, `engine::create` is the clone engine, `delegate` and `delegate_staged` are the plain-git paths.

## Which path runs

1. **Plain git fallback (`delegate`).** Taken for `--no-cow`, `--no-checkout`, `--orphan`, a Git environment override, `SHARETREE_FORCE_FALLBACK`, no repository, `core.splitIndex`, a `reference-transaction` or `post-index-change` hook, a failed reflink probe, a volume the user declined, and three engine exits (the `--from` worktree is on another filesystem, no donor on the destination's filesystem, no registration locking).
2. **Staged git (`delegate_staged`).** Only with `--sparse`, on any of the routes above.
3. **Clone engine (`engine::create`).** Everything else on Unix and, with `--windows-clone`, Windows.

## Phases per path

| Phase | Plain git | Staged git (`--sparse`) | Clone engine |
| --- | --- | --- | --- |
| Register | `git worktree add` (git runs every step) | `git worktree add --no-checkout` | the same, under the registration lock |
| Seed | none | none | plan donor, clone (macOS: whole directories first, small files ride along), verify, write the index |
| Checkout | git | cone, then `git reset --hard` | `git reset --hard` |
| Include list | after git is done (git already ran `post-checkout`) | after checkout | after checkout |
| `--warm` | not available | not available | after include |
| `post-checkout` hook | inside git, before include | `git hook run`, after include | `git hook run`, after warm |
| Summary | none | none | last |

The hook that sharetree runs itself gets `SHARETREE_IN_ADD=1`, so the installed git hook does not include and reshare a second time.

## Interruption

`interrupt::begin` runs before git registers the worktree, in the engine and in the staged path. The branch `-b` would create is resolved first (`CreatedBranch::planned`). A signal while git registers, or later until the checkout ends, removes the branch if it still points at that commit; after registration the worktree is removed as well. `interrupt::commit` after the checkout keeps the worktree. The plain git path has no handler.

## Where to look

- Include list: `src/include.rs` (see [include-module](include-module.md)); the donor is `--from` or the invoking worktree.
- Interruption history: [interrupted-add](interrupted-add.md).
