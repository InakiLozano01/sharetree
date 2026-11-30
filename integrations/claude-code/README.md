# Sharetree in Claude Code

Three POSIX `sh` scripts map Claude Code's worktree hooks onto `sharetree add` and `sharetree rm`, so the worktrees that Claude Code creates share disk blocks with the repository and receive the ignored files listed in `.worktreeinclude`. The scripts are an Agent adapter: the binary knows nothing about Claude Code. They are not supported on Windows, because `sharetree include` is Unix only.

- `worktree-create.sh` is the `WorktreeCreate` hook.
- `worktree-remove.sh` is the `WorktreeRemove` hook.
- `worktree-cleanup.sh` is a manual script for worktrees that Claude Code leaves behind.

## Install

1. Put `sharetree` on the `PATH` that Claude Code runs hooks with, and install `jq`.
2. Copy the `hooks` block of `settings.example.json` into `.claude/settings.json` (shared) or `.claude/settings.local.json` (only you), and replace `/ABSOLUTE/PATH/TO/sharetree` with the path of this checkout.
3. Start a new Claude Code session.

With a `WorktreeCreate` hook set, Claude Code stops applying `.worktreeinclude`. `sharetree add` applies it instead.

## What the hooks do

`worktree-create.sh` reads `name` and `cwd` from the hook JSON and creates `<repo>/.claude/worktrees/<name>` on the branch `worktree-<name>` with `sharetree add --no-volume`, from the base that `worktree.baseRef` selects. `<repo>` is the git root of `$CLAUDE_PROJECT_DIR`, then of `cwd`. A worktree of that name that already exists is reopened. A `worktree-<name>` branch that an earlier removal kept is checked out again instead of failing. The last line of stdout is the absolute path and nothing else goes to stdout. Any failure exits non-zero with the reason on stderr.

`worktree-remove.sh` reads `worktree_path` and runs `sharetree rm` without force, from the main worktree. Ignored files, such as an included `.env` or `node_modules/`, don't block removal. Modified or untracked files and a lock do. Then the script exits non-zero and says on stderr how to force it (`sharetree rm -f <path>`), so Claude Code reports the removal as failed. After a successful removal of a `worktree-*` branch, the script runs `git branch -d`. If git refuses because the branch is unmerged, the branch stays, stderr says how to delete it, and the script exits 0 because the worktree is gone.

## Settings

`worktree-create.sh` reads `worktree.*` from these files. The highest scope that sets a key wins.

1. Managed: `/Library/Application Support/ClaudeCode/managed-settings.json` on macOS, `/etc/claude-code/managed-settings.json` on Linux. Set `SHARETREE_CLAUDE_MANAGED_SETTINGS` to read another file. `managed-settings.d/` is not read.
2. Local: `<repo>/.claude/settings.local.json`.
3. Project: `<repo>/.claude/settings.json`.
4. User: `$CLAUDE_CONFIG_DIR/settings.json`, or `~/.claude/settings.json`.

A file that isn't a JSON object is skipped with a warning. A key of the wrong type is ignored.

| Key | Effect |
| --- | --- |
| `worktree.baseRef` | `"fresh"`, the default, starts from the cached `refs/remotes/origin/HEAD`, and from `HEAD` when that ref is missing or dangling. `"head"` starts from `HEAD`. The script never fetches. An unknown value warns and acts as `"fresh"`. |
| `worktree.symlinkDirectories` | After creation, each directory that exists in the repository becomes a symlink to it in the worktree. The script skips an entry, with a notice on stderr, when the destination exists (for example because `.worktreeinclude` placed it) or its parent directory is missing. It never creates parents. |
| `worktree.sparsePaths` | Passed to `sharetree add` as one `--sparse <dir>` each. The worktree is a cone-mode sparse checkout, and the files inside the cone are still reflinked from the donor. |

Entries of the two arrays must be relative paths inside the repository. The script ignores absolute paths and paths with `.` or `..` segments, with a warning. A branch that an earlier removal kept is checked out again, and `baseRef` doesn't apply to it.

## Clean up subagent worktrees

Claude Code keeps the worktrees of subagents and doesn't run `WorktreeRemove` for them (Claude Code 2.1.332, below). `worktree-cleanup.sh` removes them:

```sh
cd /path/to/repo
sh /path/to/sharetree/integrations/claude-code/worktree-cleanup.sh
```

It passes every registered worktree under `<repo>/.claude/worktrees/` through `worktree-remove.sh`, so it never forces. It prints one line per worktree on stdout: `removed <path>`, `removed <path>; kept branch <branch>`, or `kept <path>: <reason>`. It exits 1 if it kept any worktree and 0 otherwise. Don't run it while a session works in one of these worktrees: a clean worktree in use is removed.

## Limits

- `worktree.location` and `worktree.bgIsolation` are not honored. For the two arrays, the array of the highest scope replaces the lower ones. How Claude Code merges them across scopes is unverified.
- The tests pin this adapter's side of Claude Code's hook contract as documented on 2026-11-30. They can't notice a change in Claude Code.
- On a filesystem without reflinks, `sharetree add` falls back to plain git, so the worktree is correct but takes full size.

## Tests

`tests/claude_code.rs` runs the scripts with hook JSON on stdin against a sandbox repository. It runs in `cargo test` and needs `jq`.

## Verified against Claude Code

On 2026-11-30 I ran `claude -p` (Claude Code 2.1.332, model `sonnet`, `--max-turns 6`) in a scratch repo on Linux, with both hooks installed in `.claude/settings.local.json` and this checkout's `sharetree` first on `PATH`. The prompt started a subagent with `isolation: "worktree"`.

- Claude Code created the worktree `.claude/worktrees/agent-<id>` on the branch `worktree-agent-<id>` through `worktree-create.sh`. The ignored `.env` from `.worktreeinclude` was in it, which Claude Code doesn't do itself once the hook is set.
- Claude Code didn't call `WorktreeRemove` for the subagent worktree.
- `worktree-cleanup.sh` printed `removed <path>`, exited 0, and the worktree and its branch were gone.

The scratch repo was on tmpfs, so the check didn't exercise block sharing. `WorktreeRemove` itself is verified by the contract tests only. A real session that exits a named worktree was not run.
