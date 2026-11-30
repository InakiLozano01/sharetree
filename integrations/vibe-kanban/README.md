# Sharetree in vibe-kanban

Status: unverified. The [projects and repositories page](https://www.vibekanban.com/docs/settings/projects-repositories) (read 2026-11-30, no date or version) says the repository's setup script runs "in the repository's root directory" when the workspace starts, before the agent. It is not clear whether that is the workspace's worktree or the original checkout, and it defines no path variable. The snippet runs in the current directory and the script does nothing unless that is a linked worktree, so a wrong guess skips with a notice instead of changing the original checkout.

## Install

Add the line to the setup script in Settings, Repositories:

```sh
sh /ABSOLUTE/PATH/TO/sharetree/integrations/setup-script/sharetree-setup.sh .
```

If the notice says `not a linked worktree`, vibe-kanban ran the script in the original checkout. Report it and use the git hook instead.

See [setup-script](../setup-script/README.md) for what the script does.
