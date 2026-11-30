import { execFile } from "node:child_process"
import { Plugin, Worktree } from "@opencode/plugin"

function run(file: string, args: string[], cwd: string, signal: AbortSignal): Promise<string> {
  return new Promise((resolve, reject) => {
    execFile(file, args, { cwd, signal, encoding: "utf8", maxBuffer: 1 << 24 }, (error, stdout, stderr) => {
      if (error) reject(new Error(stderr.trim() || error.message))
      else resolve(stdout)
    })
  })
}

export default Plugin.define({
  id: "sharetree.worktrees",
  async setup(ctx) {
    await ctx.worktree.transform((editor) => {
      editor.add({
        id: "sharetree",
        async create({ sourceDirectory, directory, branch }, { signal }) {
          const ref = branch ? [branch] : []
          await run("sharetree", ["add", "--no-volume", "--detach", "--", directory, ...ref], sourceDirectory, signal)
          return { directory }
        },
        async remove({ directory, force }, { signal }) {
          try {
            const common = await run("git", ["rev-parse", "--path-format=absolute", "--git-common-dir"], directory, signal)
            await run("sharetree", ["rm", ...(force ? ["-f"] : []), directory], common.trim(), signal)
          } catch (error) {
            const message = error instanceof Error ? error.message : String(error)
            if (!force && /use --force/.test(message)) {
              throw new Worktree.OperationError({ message, forceRequired: true })
            }
            throw error
          }
        },
        async list(sourceDirectory, { signal }) {
          const text = await run("git", ["worktree", "list", "--porcelain"], sourceDirectory, signal)
          return text
            .split("\n\n")
            .filter((block) => block.startsWith("worktree "))
            .map((block, index) => ({ block, type: index === 0 ? ("root" as const) : ("worktree" as const) }))
            .filter(({ block }) => !/^prunable/m.test(block))
            .map(({ block, type }) => ({ directory: block.split("\n")[0].slice("worktree ".length), type }))
        },
      })
    })
  },
})
