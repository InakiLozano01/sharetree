# Dev host

On 2026-11-30 the VPS had no cargo, rustc or mise; docker worked. `/home/ubuntu/vps` is ext4 and `/tmp` tmpfs, so neither reflinks; sharetree falls back to git there. Reflink tests need a privileged container with loop-mounted XFS/Btrfs. A setup agent was dispatched to install a toolchain and a reusable test script; outcome recorded in [implement-spec-36](implement-spec-36.md).

On 2026-11-30 the setup agent installed Rust stable via rustup (`. "$HOME/.cargo/env"`, cargo 1.100.1) and `sharetree` into `~/.local/bin`, built at `2a6b57b`. Baseline at that commit: fmt and clippy pass; `cargo test` fails `bundled_short_options_preserve_branch_arguments_and_quiet` (mode diff on `bin/tool.sh`) under the host's umask 0002 and passes under umask 022, a base issue. A privileged-docker script runs the suite on XFS and Btrfs loop mounts (about 32 s warm); its notes live outside the repo at `/tmp/claude-1001/sharetree-notes/`. CI runs on `pull_request` and on push to `main` only.

On 2026-11-30 the umask failure was traced to the test, not to sharetree: `tests/dropin.rs:607` at `d3c98c0` compares the new worktree with the primary checkout, whose `bin/tool.sh` the fixture chmods to 0755, while git checks out 0775 under umask 0002. Stock git and `sharetree add` produced identical modes on the fallback path. Tracked in [#50](https://github.com/InakiLozano01/sharetree/issues/50).
