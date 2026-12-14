import { Effect, Schema } from "effect"
import { Reviews } from "../../review/Reviews.ts"
import { WorkflowEngine } from "../../workflows/WorkflowEngine.ts"
import { ToolError } from "../tool.ts"
import { ann, boardDefOf, okNote, optStrArr, READ_FLAGS, str, strArr } from "../toolHelpers.ts"
import { threadTool } from "./common.ts"

export const SubmitReview = boardDefOf(
  "submit_review",
  "Report the outcome of your review. Call it once, when the review is complete. Serious issues are sent to the task's agent to fix.",
  {
    verdict: ann(
      Schema.Literals(["pass", "needs_fixes"]),
      "needs_fixes if anything must be fixed before merging (list it in serious_issues); pass if it's ready to merge as far as correctness goes",
    ),
    summary: str("A few sentences: what you reviewed and what you found, including minor issues and suggestions worth mentioning"),
    serious_issues: strArr(
      "Problems that must be fixed before merging: bugs that cause wrong behaviour, crashes, data loss, security holes, or a broken build or tests. One entry per issue: where (file:line), what goes wrong, and how to fix it. Empty if there are none. Style, nits and optional suggestions don't belong here.",
    ),
    minor_issues: optStrArr(
      "Minor issues and suggestions that don't block merging but may be worth a follow-up: one short entry each. Empty if there are none. Mention them in the summary too.",
    ),
  },
  okNote,
  { ...READ_FLAGS, reviewersOnly: true },
)

const asList = (v: unknown): unknown => (typeof v === "string" ? (v.trim() === "" ? [] : [v]) : v)

export const reviewTools = Effect.gen(function* () {
  const reviews = yield* Reviews
  const engine = yield* WorkflowEngine
  return {
    submitReview: threadTool(
      SubmitReview,
      (params, caller) =>
        caller.task.kind === "review" && caller.task.task_type === "workflow"
          ? engine.submit(caller.task, caller.run.id, params).pipe(Effect.catchTag("WorkflowRefused", (e) => Effect.fail(ToolError.other(e.reason))))
          : reviews.submit(caller.task, caller.run.id, params).pipe(Effect.catchTag("ReviewRefused", (e) => Effect.fail(ToolError.other(e.reason)))),
      {
        prepare: (args) => ({
          ...args,
          ...("serious_issues" in args ? { serious_issues: asList(args["serious_issues"]) } : {}),
          ...("minor_issues" in args ? { minor_issues: asList(args["minor_issues"]) } : {}),
        }),
      },
    ),
  }
})
