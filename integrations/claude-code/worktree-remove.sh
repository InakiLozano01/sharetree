#!/bin/sh
set -eu

exec 1>&2

die() {
    echo "worktree-remove: $*" >&2
    exit 1
}

command -v jq >/dev/null 2>&1 || die "jq is required"
command -v sharetree >/dev/null 2>&1 || die "sharetree is not on PATH"

path=$(jq -r '.worktree_path // empty') || die "stdin is not valid JSON"
[ -n "$path" ] || die "input has no worktree_path"

branch=$(git -C "$path" symbolic-ref -q --short HEAD 2>/dev/null || true)
main=$(git -C "$path" worktree list --porcelain 2>/dev/null | sed -n '1s/^worktree //p' || true)
[ -n "$main" ] || die "$path is not a git worktree"

if ! (cd "$main" && sharetree rm "$path"); then
    echo "worktree-remove: kept $path"
    echo "  If it has changes, commit, stash or remove them, or discard them with: sharetree rm -f $path"
    echo "  If it is locked, unlock it first: git worktree unlock $path"
    exit 1
fi

case $branch in
worktree-*)
    if ! err=$(git -C "$main" branch -d "$branch" 2>&1); then
        printf '%s\n' "$err"
        echo "worktree-remove: kept branch $branch; git branch -D $branch would delete it with its unmerged commits"
    fi
    ;;
esac
