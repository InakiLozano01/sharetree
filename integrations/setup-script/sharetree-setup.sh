set -eu

cd -- "${1:-.}"

if ! command -v sharetree >/dev/null 2>&1; then
    echo "sharetree-setup: sharetree is not on PATH, skipping" >&2
    exit 0
fi

if [ "$(git rev-parse --absolute-git-dir)" = "$(git rev-parse --path-format=absolute --git-common-dir)" ]; then
    echo "sharetree-setup: $PWD is not a linked worktree, skipping" >&2
    exit 0
fi

sharetree include .
if [ "$(uname -s)" = Darwin ]; then
    sharetree reshare
else
    ( trap '' HUP; exec sharetree reshare ) </dev/null >"$(git rev-parse --absolute-git-dir)/sharetree-reshare.log" 2>&1 &
fi
