# Sharetree in Sculptor

Status: location verified, working directory unverified. The [workspaces page](https://github.com/imbue-ai/sculptor/blob/main/docs/help/workspaces.md) (last changed 2026-11-19; Sculptor v0.50.0 was released 2026-11-16) says each repository has a **Setup command**, "a shell command (e.g. `npm install`) run when a workspace is created", under Settings, Repositories. It does not say where the command runs or define any path variable, so the snippet runs in the current directory and the script does nothing unless that is a linked worktree.

A workspace is a git worktree by default. Clone, in-place and jj workspaces (Settings, Experimental) are not linked worktrees of your repository, so the script skips them.

## Install

Add the line to the repository's setup command:

```sh
sh /ABSOLUTE/PATH/TO/sharetree/integrations/setup-script/sharetree-setup.sh .
```

See [setup-script](../setup-script/README.md) for what the script does.
