# Dev host

On 2026-11-30 the VPS had no cargo, rustc or mise; docker worked. `/home/ubuntu/vps` is ext4 and `/tmp` tmpfs, so neither reflinks; sharetree falls back to git there. Reflink tests need a privileged container with loop-mounted XFS/Btrfs. A setup agent was dispatched to install a toolchain and a reusable test script; outcome recorded in [implement-spec-36](implement-spec-36.md).
