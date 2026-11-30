#!/bin/sh
set -eu

exec 3>&1 1>&2

die() {
    echo "worktree-create: $*" >&2
    exit 1
}

safe_rel() {
    case $1 in
    /*) return 1 ;;
    esac
    case "/$1/" in
    */./* | */../* | *//*) return 1 ;;
    esac
}

command -v jq >/dev/null 2>&1 || die "jq is required"
command -v sharetree >/dev/null 2>&1 || die "sharetree is not on PATH"

input=$(cat)
name=$(printf '%s' "$input" | jq -r '.name // empty') || die "stdin is not valid JSON"
cwd=$(printf '%s' "$input" | jq -r '.cwd // empty')

[ -n "$name" ] || die "input has no name"
safe_rel "$name" || die "invalid worktree name: $name"
git check-ref-format "refs/heads/worktree-$name" || die "name can't be part of a branch name: $name"

root=
for dir in "${CLAUDE_PROJECT_DIR:-}" "$cwd"; do
    [ -n "$dir" ] || continue
    top=$(git -C "$dir" rev-parse --show-toplevel 2>/dev/null) || continue
    root=$(cd "$top" && pwd -P) && break
done
[ -n "$root" ] || die "no git work tree found from CLAUDE_PROJECT_DIR or cwd"

branch=worktree-$name
path=$root/.claude/worktrees/$name

if [ -d "$path" ] && git -C "$root" worktree list --porcelain -z | tr '\0' '\n' | grep -Fxq "worktree $path"; then
    printf '%s\n' "$path" >&3
    exit 0
fi

mkdir -p "$root/.claude/worktrees"
[ "$(cd "$root/.claude/worktrees" && pwd -P)" = "$root/.claude/worktrees" ] ||
    die "$root/.claude/worktrees goes through a symlink"

set -- --no-volume
start=HEAD
if git -C "$root" show-ref --verify --quiet "refs/heads/$branch"; then
    start=$branch
else
    set -- "$@" -b "$branch"
fi

(cd "$root" && sharetree add "$@" -- "$path" "$start") || die "sharetree add failed"

printf '%s\n' "$path" >&3
