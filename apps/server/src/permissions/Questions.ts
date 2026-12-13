import { Context, Effect, Layer, Ref, Result, Schema } from "effect"
import { quizCardOf } from "@huntaway/contracts"
import type { QuestionOption, QuestionRequest, RequestResolution, Task, TaskId } from "@huntaway/contracts"
import { Runs } from "../runs/Runs.ts"
import type { SendRefused } from "../runs/Runs.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { ThreadStore } from "../threads/ThreadStore.ts"

export class QuestionNotFound extends Schema.TaggedError<QuestionNotFound, { readonly brand: unique symbol }>()("QuestionNotFound", {
  task_id: Schema.String,
  request_id: Schema.String,
}) {}

export class QuestionClosed extends Schema.TaggedError<QuestionClosed, { readonly brand: unique symbol }>()("QuestionClosed", {
  reason: Schema.Literals(["answered", "moved_on"]),
  detail: Schema.String,
}) {}

export class AnswerInvalid extends Schema.TaggedError<AnswerInvalid, { readonly brand: unique symbol }>()("AnswerInvalid", {
  reason: Schema.String,
}) {}

export class ApprovalRefused extends Schema.TaggedError<ApprovalRefused, { readonly brand: unique symbol }>()("ApprovalRefused", {
  reason: Schema.Literals(["not_pending", "agent_running"]),
  detail: Schema.String,
}) {}

export type MergeDecider = (task: TaskId, approve: boolean) => Effect.Effect<Task, TaskNotFound | ApprovalRefused>

export type QuizAnswerer = (
  task: TaskId,
  request: QuestionRequest,
  answer: { readonly choices: ReadonlyArray<string>; readonly text: string | null },
) => Effect.Effect<{ readonly text: string; readonly record: Effect.Effect<void> }>

export const APPROVE = "Approve"
export const DENY = "Deny"
export const MAX_OPTIONS = 9
export const QUESTION_ID = "q"

export interface Answer {
  readonly choices?: ReadonlyArray<string> | undefined
  readonly text?: string | null | undefined
}

export const checkAnswer = (
  q: QuestionRequest["questions"][number],
  answer: Answer,
): Result.Result<{ readonly choices: ReadonlyArray<string>; readonly text: string | null }, string> => {
  const options = (q.options ?? []).map((o) => o.label)
  const choices: Array<string> = []
  for (const raw of answer.choices ?? []) {
    const c = raw.trim()
    if (!options.includes(c)) return Result.fail(`"${c}" isn't one of the question's options`)
    if (!choices.includes(c)) choices.push(c)
  }
  const text = answer.text?.trim() || null
  if (text !== null && options.length > 0 && q.allow_other === false) return Result.fail("this question takes one of its options, not an answer of your own")
  const picked = choices.length + (text === null ? 0 : 1)
  if (picked === 0) return Result.fail("pick an option or write an answer")
  if (picked > 1 && q.multi_select !== true) return Result.fail("this question takes one answer")
  return Result.succeed({ choices, text })
}

export interface QuestionCard {
  readonly question: string
  readonly options: ReadonlyArray<QuestionOption>
  readonly multi_select: boolean
  readonly allow_other: boolean
}

export interface QuestionArgs {
  readonly question: string
  readonly options?: ReadonlyArray<{ readonly label: string; readonly description?: string }> | undefined
  readonly multi_select?: boolean | undefined
  readonly allow_other?: boolean | undefined
}

export const card = (args: QuestionArgs): Result.Result<QuestionCard, string> => {
  const question = args.question.trim()
  if (question === "") return Result.fail("request_user_input needs a question")
  const options: Array<QuestionOption> = []
  for (const o of args.options ?? []) {
    const label = o.label.trim()
    if (label === "") return Result.fail("each of request_user_input's options needs a label")
    if (options.some((x) => x.label === label)) return Result.fail(`request_user_input's options must have different labels ("${label}" is there twice)`)
    const description = o.description?.trim() ?? ""
    options.push(description === "" ? { label } : { label, description })
  }
  if (options.length > MAX_OPTIONS) return Result.fail(`request_user_input takes at most ${MAX_OPTIONS} options`)
  return Result.succeed({ question, options, multi_select: args.multi_select ?? false, allow_other: args.allow_other ?? true })
}

const lines = (s: string): Array<string> => {
  if (s === "") return []
  const out = s.split("\n").map((l) => (l.endsWith("\r") ? l.slice(0, -1) : l))
  if (s.endsWith("\n")) out.pop()
  return out
}

export const replyText = (question: string, choices: ReadonlyArray<string>, text: string | null): string => {
  const quoted = lines(question).map((l) => `> ${l}`.trimEnd())
  const answers = text === null ? choices : [...choices, text]
  const reply = answers.length === 1 ? (answers[0] ?? "") : answers.map((a) => `- ${a.replaceAll("\n", "\n  ")}`).join("\n")
  return `${quoted.join("\n")}\n\n${reply}`
}

export type Settled = "replied" | "replaced" | "expired"

export const SETTLED: { readonly [S in Settled]: string } = {
  replied: "Answered with a message instead",
  replaced: "Replaced by a later question",
  expired: "Expired: its run ended before it was answered",
}

export const questionRequest = (c: QuestionCard, callId: string): Omit<QuestionRequest, "id" | "resolution"> => ({
  type: "question",
  questions: [
    {
      id: QUESTION_ID,
      question: c.question,
      ...(c.options.length === 0 ? {} : { options: c.options }),
      multi_select: c.multi_select,
      allow_other: c.allow_other,
    },
  ],
  metadata: { question: c.question, options: c.options, multi_select: c.multi_select, allow_other: c.allow_other, call_id: callId },
})

export class Questions extends Context.Service<Questions>()("huntaway-server/permissions/Questions", {
  make: Effect.gen(function* () {
    const threads = yield* Threads
    const readers = yield* ThreadReaders
    const store = yield* ThreadStore
    const tasks = yield* TaskRepo
    const runs = yield* Runs
    const decider = yield* Ref.make<MergeDecider | null>(null)
    const quiz = yield* Ref.make<QuizAnswerer | null>(null)

    const ask = Effect.fn("Questions.ask")(function* (task: TaskId, callId: string, c: QuestionCard) {
      if (!(yield* readers.asked(task, callId))) yield* threads.openRequest(task, questionRequest(c, callId))
    })

    const settle = Effect.fn("Questions.settle")(function* (task: TaskId, how: Settled) {
      const resolution: RequestResolution = { outcome: "cancel", message: SETTLED[how] }
      for (const open of yield* readers.openQuestions(task)) yield* threads.resolveRequest(task, open.request.id, resolution).pipe(Effect.ignore)
    })

    const answer = Effect.fn("Questions.answer")(function* (task: TaskId, requestId: string, given: Answer) {
      if ((yield* tasks.get(task)) === null) return yield* new TaskNotFound({ id: task })
      const stored = yield* store.request(task, requestId)
      const asked = stored?.request
      if (stored === null || asked?.type !== "question" || asked.metadata?.["call_id"] === undefined || asked.metadata["connection"] !== undefined) {
        return yield* new QuestionNotFound({ task_id: task, request_id: requestId })
      }
      const [q] = asked.questions
      if (asked.resolution !== undefined) return yield* new QuestionClosed({ reason: "answered", detail: "this question has been answered already" })
      if (stored.write_no !== null && (yield* readers.movedOn(task, stored.write_no))) {
        return yield* new QuestionClosed({ reason: "moved_on", detail: "the conversation has moved on since this was asked: reply in the thread instead" })
      }
      const checked = checkAnswer(q, given)
      if (Result.isFailure(checked)) return yield* new AnswerInvalid({ reason: checked.failure })
      const { choices, text } = checked.success
      yield* threads
        .resolveRequest(task, requestId, { outcome: "answer", answers: { [QUESTION_ID]: text === null ? choices : [...choices, text] } })
        .pipe(
          Effect.catchTag("RequestNotOpen", () => Effect.fail(new QuestionClosed({ reason: "answered", detail: "this question has been answered already" }))),
        )
      const decide = asked.metadata?.["merge_approval"] === true ? yield* Ref.get(decider) : null
      const answerer = quizCardOf(asked) === null ? null : yield* Ref.get(quiz)
      const quizzed = answerer === null ? null : yield* answerer(task, asked, { choices, text })
      const acted: Effect.Effect<Task, TaskNotFound | ApprovalRefused | SendRefused> =
        decide !== null
          ? decide(task, choices.includes(APPROVE))
          : runs.send(task, { text: quizzed?.text ?? replyText(q.question, choices, text), source: "user" })
      const sent = yield* acted.pipe(Effect.tapError(() => threads.openRequest(task, asked).pipe(Effect.ignore)))
      yield* settle(task, "replied")
      if (quizzed !== null) yield* quizzed.record
      return sent
    })

    return { ask, settle, answer, onMergeApproval: (d: MergeDecider) => Ref.set(decider, d), onQuizAnswer: (a: QuizAnswerer) => Ref.set(quiz, a) }
  }),
}) {
  static readonly layer = Layer.effect(Questions, Questions.make)
}
