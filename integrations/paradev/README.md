# Sharetree in Paradev

Status: verified against [Paradev's lifecycle scripts page](https://docs.paradev.com/setup-teardown-scripts), read 2026-11-30. The page has no date or version.

Setup commands live in `<repo>/.paradev/config.json` (or `.superset/config.json` for a repository set up before the rename), in a workspace-level `.paradev/config.json`, or in the user override `~/.paradev/projects/<repo-path>/config.json`. They run in order in the workspace directory. `PARADEV_WORKSPACE_PATH` is the path of the workspace worktree. `SUPERSET_WORKSPACE_PATH` has the same value and wins when both are set.

## Install

Append the command from [`config.json`](config.json) to the `setup` array of the file you use. A `config.local.json` with `{"setup": {"after": [...]}}` adds it for you alone.

See [setup-script](../setup-script/README.md) for what the script does.
