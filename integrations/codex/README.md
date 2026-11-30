# Sharetree in the Codex app

Status: unverified. The official [local environments page](https://learn.chatgpt.com/docs/environments/local-environment) (read 2026-11-30, no date or version) says setup scripts "run automatically when Codex creates a new worktree at the start of a new chat" and that Codex "stores this configuration inside the `.codex` folder at the root of your project". It documents neither the file schema nor any path variable.

- Schema: `environment.toml` follows the file other users have published (for example [samwize, 2026-10-19](https://samwize.com/2026/10/19/my-codex-setup-needed-fewer-instructions/): `version = 1`, `name`, `[setup]` with `script`). Codex may rewrite the file when you edit the environment in its settings.
- Path variable: `CODEX_WORKTREE_PATH` is only proposed in [openai/codex#13576](https://github.com/openai/codex/issues/13576), which was closed as a duplicate on 2026-03-26. The snippet uses `${CODEX_WORKTREE_PATH:-.}`, so it works from the current directory when the variable is unset.
- Worktrees that other tools create do not always run the environment ([openai/codex#27584](https://github.com/openai/codex/issues/27584)).

## Install

Create a local environment in the app's settings (`codex://settings`) and paste the `script` value into its setup script, or merge [`environment.toml`](environment.toml) into `.codex/environments/environment.toml`. Select the environment when you start the chat. Codex also reads `.worktreeinclude`, and `sharetree include` skips what is already in place.

```sh
sh /ABSOLUTE/PATH/TO/sharetree/integrations/setup-script/sharetree-setup.sh "${CODEX_WORKTREE_PATH:-.}"
```

See [setup-script](../setup-script/README.md) for what the script does.
