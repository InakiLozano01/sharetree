# Open issue review

On 2026-12-25 every open issue was checked against the code. Test names are the evidence.

| Issue | Finding |
| --- | --- |
| #6 | Open until a release exists. `scripts/update-aur.sh` fills in the checksums; both packages still need a `makepkg` build on Arch. |
| #15 | The creation and recovery slice is done. The rest of the spec, splitting volume and overlay code, has no user-visible problem behind it. |
| #17 | Done in #9. `dropin::registration_lock_failure_stops_quiet_add_before_registration`, `fallback::*`, `dropin::explicit_git_worktree_never_resets_the_source`. |
| #18 | Done in #9 and #52. `rollback::*`, `dropin::failed_post_checkout_hook_keeps_worktree`, `warm::warm_rollback_removes_clones_from_a_tracked_directory`, `dropin::concurrent_creates`. |
| #19 | Done. CI runs Btrfs, XFS with tmpfs, APFS and ReFS fixtures that fail when skipped. |
| #20 | Done through `reshare --all`, `du`, and the T3 and git-shim adapters. |
| #23 | Not done. It asks for measurements, and no decision waits for them: [ADR 005](../adr/005-relocatable-warm-caches.md) and [ADR 008](../adr/008-package-store-advice.md) already fix how caches and package stores are treated. |
| #24 | The sharetree side is done (`integrations/t3`, `integrations/git-shim`). The recovery gaps in the comments are in T3's own code. |
| #25 | Donor ranking, nested worktrees and hardlinks were done in #29 and #32. `add` across Btrfs subvolumes was missing and is added in this change. |
| #27 | Hook failure and signals were done in #32 and #52. Killed adds, removals cut after unregistration and abbreviated `--lock` are added in this change. |
| #30 | `PendingFile` already owns each clone and creates it without replacing anything. Cleanup errors are now printed. Moving publication to a rename would add one rename per file to a directory that the pending record already covers. |
| #33, #35 | Installer, version with commit, release rehearsal and host instructions are in place. Both need the first tag. |
| #34 | A `git` wrapper on `PATH` returned sharetree's own registration step to sharetree. |
| #50 | The test compared against the primary checkout. |
| #60 | Parking falls back to a directory beside the worktree since #28. The report came from an older build with the same version number. `removal_recovery::rm_parks_beside_a_worktree_on_another_filesystem`. |
| #61 | `integrations/git-shim`. |
| #62 | `rm --sync` names what exists when it returns. The single event in the report was not reproduced. |
