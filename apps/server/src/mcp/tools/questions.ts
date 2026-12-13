import { Effect, Result, Schema } from "effect"
import { card, MAX_OPTIONS, Questions } from "../../permissions/Questions.ts"
import { RunRepo } from "../../runs/RunRepo.ts"
import { ToolError } from "../tool.ts"
import { boardDefOf, okNote, optAnn, optBool, optStr, READ_FLAGS, str } from "../toolHelpers.ts"
import { threadTool } from "./common.ts"

export const RequestUserInput = boardDefOf(
  "request_user_input",
  "Flag this task as 'Needs attention' because you need an answer, decision or information from the user. " +
    "The board shows your question as a card in the thread. When the possible answers are known (a choice between approaches, " +
    "yes or no, which of several things to do), give them as options: the user then answers with a click (or keys 1-9), and " +
    "can still write their own answer unless allow_other is false. After calling it, end your turn with the question (and " +
    "what the user needs to know to answer it); the user's reply (the options they picked, or what they wrote) will resume " +
    `the conversation. Up to ${MAX_OPTIONS} options.`,
  {
    question: str("The question, short enough to show on the task's card (e.g. 'Which database should the cache use?')"),
    options: optAnn(
      Schema.Array(Schema.Struct({ label: str("The answer, in a few words"), description: optStr("What picking it means, or its trade-offs") })).check(
        Schema.isMaxLength(MAX_OPTIONS),
      ),
      "The answers to pick from, if they're known; put the one you recommend first",
    ),
    multi_select: optBool("Let the user pick more than one option (default false)"),
    allow_other: optBool("Offer a free-text answer besides the options (default true)"),
  },
  okNote,
  READ_FLAGS,
)

export const FinishWork = boardDefOf(
  "finish_work",
  "Say that the work you were asked for in the task's current column is complete, when its prompt asks you to (a project's workflow " +
    "can wait for this rather than for your turn to end). Call it once the work is done, then end your turn with a summary. Don't call it " +
    "when you're stopping for another reason, such as to ask the user something with request_user_input.",
  {},
  okNote,
  { rerunnable: true },
)

const labelsAsOptions = (args: Readonly<Record<string, unknown>>): Readonly<Record<string, unknown>> =>
  Array.isArray(args["options"]) ? { ...args, options: args["options"].map((o: unknown) => (typeof o === "string" ? { label: o } : o)) } : args

export const ASKED_WITH_OPTIONS =
  "The user will be notified and shown your question with its options. End your turn now; their answer (the options " +
  "they picked, or what they wrote) comes as their next message."
export const ASKED = "The user will be notified. End your turn now with your question."
export const FINISHED = "Recorded that the work is done. End your turn now with a summary of what you did."

export const questionTools = Effect.gen(function* () {
  const questions = yield* Questions
  const runs = yield* RunRepo

  return {
    requestUserInput: threadTool(
      RequestUserInput,
      (params, caller) =>
        Effect.gen(function* () {
          const asked = card(params)
          if (Result.isFailure(asked)) return yield* ToolError.other(asked.failure)
          yield* runs.update(caller.run.id, { attention: asked.success.question })
          yield* questions
            .ask(caller.task.id, caller.call_id, asked.success)
            .pipe(Effect.catchTag("TaskNotFound", () => Effect.fail(ToolError.other("unknown task"))))
          return { ok: true, note: asked.success.options.length > 0 ? ASKED_WITH_OPTIONS : ASKED }
        }),
      { prepare: labelsAsOptions },
    ),
    finishWork: threadTool(FinishWork, (_params, caller) => Effect.as(runs.update(caller.run.id, { finished: true }), { ok: true, note: FINISHED })),
  }
})
