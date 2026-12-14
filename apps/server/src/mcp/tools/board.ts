import { BOARD_TOOLS } from "@huntaway/shared"
import { Effect } from "effect"
import { McpServers } from "../McpServers.ts"
import type { RegisteredTool } from "../McpServers.ts"
import { a2uiTools } from "./a2ui.ts"
import { automationTools } from "./automations.ts"
import { connectionTools } from "./connections.ts"
import { learningTools } from "./learning.ts"
import { penTools } from "./pens.ts"
import { projectTools } from "./projects.ts"
import { questionTools } from "./questions.ts"
import { reviewTools } from "./review.ts"
import { suggestionTools } from "./suggestions.ts"
import { taskTools } from "./tasks.ts"
import { trackingTools } from "./tracking.ts"
import { waitTools } from "./wait.ts"
import { workflowTools } from "./workflows.ts"

export { BOARD_TOOLS }

const rank = (r: RegisteredTool) => {
  const i = BOARD_TOOLS.indexOf(r.tool.name)
  return i === -1 ? BOARD_TOOLS.length : i
}

export const BoardTools = McpServers.register(
  "huntaway",
  Effect.map(
    Effect.all(
      [
        questionTools,
        connectionTools,
        trackingTools,
        waitTools,
        projectTools,
        taskTools,
        penTools,
        suggestionTools,
        a2uiTools,
        reviewTools,
        learningTools,
        automationTools,
        workflowTools,
      ],
      { concurrency: 1 },
    ),
    (groups) => groups.flatMap(Object.values).toSorted((a, b) => rank(a) - rank(b)),
  ),
)
