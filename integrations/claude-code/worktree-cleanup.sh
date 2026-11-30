#!/bin/sh
set -eu

die() {
    echo "worktree-cleanup: $*" >&2
    exit 1
}

command -v jq >/dev/null 2>&1 || die "jq is required"

root=
for dir in "${CLAUDE_PROJECT_DIR:-}" .; do
    [ -n "$dir" ] || continue
    top=$(git -C "$dir" rev-parse --show-toplevel 2>/dev/null) || continue
    root=$(cd "$top" && pwd -P) && break
done
[ -n "$root" ] || die "no git work tree found from CLAUDE_PROJECT_DIR or the current directory"

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
worktrees=$(git -C "$root" worktree list --porcelain -z | tr '\0' '\n' | sed -n 's/^worktree //p')

kept=0
while IFS= read -r wt; do
    case $wt in
    "$root/.claude/worktrees/"?*) ;;
    *) continue ;;
    esac

    branch=$(git -C "$wt" symbolic-ref -q --short HEAD 2>/dev/null || true)
    if err=$(jq -n --arg path "$wt" '{worktree_path: $path}' | sh "$here/worktree-remove.sh" 2>&1); then
        case $branch in
        worktree-*)
            if git -C "$root" show-ref --verify -q "refs/heads/$branch"; then
                echo "removed $wt; kept branch $branch"
                continue
            fi
            ;;
        esac
        echo "removed $wt"
    else
        kept=$((kept + 1))
        echo "kept $wt: $(printf '%s\n' "$err" | head -n 1)"
    fi
done <<LIST
$worktrees
LIST

[ "$kept" -eq 0 ]
