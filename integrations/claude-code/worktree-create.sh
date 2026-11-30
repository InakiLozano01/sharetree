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

if [ -n "${SHARETREE_CLAUDE_MANAGED_SETTINGS:-}" ]; then
    managed=$SHARETREE_CLAUDE_MANAGED_SETTINGS
elif [ "$(uname -s)" = Darwin ]; then
    managed="/Library/Application Support/ClaudeCode/managed-settings.json"
else
    managed=/etc/claude-code/managed-settings.json
fi

set --
for file in "$managed" "$root/.claude/settings.local.json" "$root/.claude/settings.json" "${CLAUDE_CONFIG_DIR:-${HOME:?HOME is not set}/.claude}/settings.json"; do
    [ -f "$file" ] || continue
    if jq -e 'type == "object"' "$file" >/dev/null 2>&1; then
        set -- "$@" "$file"
    else
        echo "warning: ignoring $file: not a readable JSON object" >&2
    fi
done

settings=$(jq -n -c '
    [inputs] as $docs
    | def pick($key): first($docs[] | try .worktree[$key] catch empty | select(. != null)) // null;
    {
        baseRef: pick("baseRef"),
        symlinkDirectories: pick("symlinkDirectories"),
        sparsePaths: pick("sparsePaths")
    }
' /dev/null "$@")

list_paths() {
    printf '%s' "$settings" | jq -r --arg key "$1" '.[$key] | arrays | .[] | strings' |
        while IFS= read -r entry; do
            entry=${entry%/}
            if safe_rel "$entry"; then
                printf '%s\n' "$entry"
            else
                echo "warning: ignoring worktree.$1 entry '$entry': not a path inside the repo" >&2
            fi
        done
}

baseref=$(printf '%s' "$settings" | jq -r '.baseRef | strings')
case $baseref in
head | fresh | '') ;;
*) echo "warning: unknown worktree.baseRef '$baseref'; using \"fresh\"" >&2 ;;
esac

start=HEAD
if [ "$baseref" != head ]; then
    remote_head=$(git -C "$root" symbolic-ref -q refs/remotes/origin/HEAD || true)
    if [ -n "$remote_head" ] && git -C "$root" rev-parse -q --verify "$remote_head^{commit}" >/dev/null; then
        start=$remote_head
    fi
fi

symlink_dirs=$(list_paths symlinkDirectories)
sparse_paths=$(list_paths sparsePaths)

set -- --no-volume
if git -C "$root" show-ref --verify --quiet "refs/heads/$branch"; then
    start=$branch
else
    set -- "$@" -b "$branch"
fi
while IFS= read -r entry; do
    if [ -n "$entry" ]; then set -- "$@" --sparse "$entry"; fi
done <<EOF
$sparse_paths
EOF

(cd "$root" && sharetree add "$@" -- "$path" "$start") || die "sharetree add failed"

while IFS= read -r entry; do
    [ -n "$entry" ] || continue
    [ -e "$root/$entry" ] || continue
    if [ -e "$path/$entry" ] || [ -L "$path/$entry" ]; then
        echo "notice: symlinkDirectories: skipped $entry: destination exists"
        continue
    fi
    parent=$path/$(dirname -- "$entry")
    if [ -d "$parent" ] && real=$(cd "$parent" && pwd -P) && case $real in "$path" | "$path"/*) true ;; *) false ;; esac; then
        ln -s "$root/$entry" "$path/$entry"
    else
        echo "notice: symlinkDirectories: skipped $entry: parent directory is missing or outside the worktree"
    fi
done <<EOF
$symlink_dirs
EOF

printf '%s\n' "$path" >&3
