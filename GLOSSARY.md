# sharetree

Copy-on-write git worktrees: a new worktree shares disk blocks with files another worktree already holds.

## Language

**Donor**:
An existing worktree whose files a new worktree shares blocks with.
_Avoid_: source, base

**Include list**:
The ignored paths a user names in `.worktreeinclude` for every new worktree to receive from the **Donor**, even when they must be copied.
_Avoid_: worktree include, copy list

**Warm cache**:
Ignored build output that sharetree chooses to share from the **Donor** only where blocks can be shared, never credentials or non-relocatable paths.
_Avoid_: include, warm files

**Agent adapter**:
Code or configuration outside the binary that maps a coding agent's worktree lifecycle onto sharetree commands.
_Avoid_: integration hook

**Reshare**:
Restoring block sharing between a worktree's unchanged tracked files and a **Donor**'s copies after something else wrote them.
_Avoid_: dedupe, relink
