// Added by `heavy install`; `heavy uninstall` removes it.
// Asks Heavy, the resource manager, about each shell command before it runs.
import { spawnSync } from "node:child_process"
import { homedir } from "node:os"

export default {
  id: "heavy",
  async setup(ctx) {
    await ctx.tool.hook("execute.before", async (event) => {
      if (event.tool !== "shell" && event.tool !== "bash") return
      let answer
      try {
        const run = spawnSync(`${homedir()}/.local/bin/heavy`, ["hook", "--agent", "open-code"], {
          input: JSON.stringify({ tool_name: event.tool, tool_input: event.input, session_id: event.sessionID }),
          encoding: "utf8",
          timeout: 10000,
        })
        answer = JSON.parse(run.stdout)
      } catch {
        return // Heavy is missing or had nothing to say
      }
      if (answer.decision === "deny") throw new Error(answer.reason)
    })
  },
}
