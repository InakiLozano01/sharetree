# Sharetree in Conductor

Status: verified against [Conductor's scripts page](https://www.conductor.build/docs/core/scripts), read 2026-11-30. The page has no date or version.

Conductor has no config file for this. Setup scripts are edited in the app under Settings, the repository, then the Scripts tab, and "saved in each person's Conductor, not in the repository". They run after Conductor creates a workspace and checks out the tracked files, from the workspace directory. `CONDUCTOR_WORKSPACE_PATH` is the workspace directory. Conductor applies `.worktreeinclude` itself, and `sharetree include` skips what is already in place.

## Install

Add the line to the repository's setup script on the Scripts tab, after your install step:

```sh
sh /ABSOLUTE/PATH/TO/sharetree/integrations/setup-script/sharetree-setup.sh "$CONDUCTOR_WORKSPACE_PATH"
```

See [setup-script](../setup-script/README.md) for what the script does.
