# Sharetree in OpenCode

A server plugin that registers `sharetree` as OpenCode's worktree strategy. OpenCode's create, remove and list operations then run `sharetree add --detach`, `sharetree rm` and `git worktree list`, so each worktree starts as a copy-on-write checkout of the project.

Status: verified against OpenCode 2.4.3 (`@opencode/plugin` 2.4.3, checked 2026-11-30). With a real `opencode serve` loading `index.ts` from `.opencode/plugins/` and from a `plugins` path, `POST /api/worktree` created a worktree through the plugin, `GET /api/worktree` listed it with strategy `sharetree`, `DELETE` without force refused a dirty worktree with `forceRequired: true`, and `DELETE` with force removed it. The disk used for that run had no reflink support, so sharetree took its plain `git worktree add` fallback. Block sharing itself is covered by sharetree's own tests, not by this check.

## Install

Install `sharetree` on the PATH of the OpenCode server. Put the project and the worktree directory on a filesystem that supports sharing blocks.

`index.ts` is the whole plugin. OpenCode supplies `@opencode/plugin` at run time, so no install step is needed on the server.

For one project, copy `index.ts` to `.opencode/plugins/sharetree/index.ts`. OpenCode loads it on its own.

For every project, put `index.ts` in a directory and list that directory in `opencode.jsonc`:

```jsonc
{
  "plugins": ["/absolute/path/to/sharetree-plugin"]
}
```

OpenCode selects the strategy as soon as the plugin registers it. The `worktree.directory` setting still decides where worktrees go.

## Behaviour

- Create: OpenCode's optional `branch` is a starting ref, so the worktree is detached at it, as with OpenCode's own strategy. Without one it starts at `HEAD`. The plugin passes `--no-volume` so a prompt never blocks the server.
- Remove: runs `sharetree rm`, and with `force` runs `sharetree rm -f`. A refusal for modified or untracked files becomes OpenCode's `forceRequired` error.
- List: the main checkout as `root` and the other registered worktrees as `worktree`, skipping prunable ones.

## Check

```sh
npm install --no-package-lock
npm run typecheck
```

CI runs the same two commands in `integrations/opencode`.
