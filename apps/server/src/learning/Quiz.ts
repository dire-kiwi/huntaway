import { Context, Effect, Layer, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { isApplied, ObjectiveId, QUIZ_DONT_KNOW, QUIZ_HINT, QUIZ_METADATA, QuestionId, quizCardOf } from "@huntaway/contracts"
import type { Mark, ProjectId, QuestionKind, QuestionRequest, QuizCard, QuizQuestion, RequestResolution, Task, TaskId, Unavailable } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { MAX_OPTIONS, QUESTION_ID, Questions } from "../permissions/Questions.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { legacyId } from "../threads/model.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { ThreadStore } from "../threads/ThreadStore.ts"
import { decide, RULE } from "./decide.ts"
import type { SubjectDecision } from "./decide.ts"
import { LEARNING_OFF } from "./Learning.ts"
import { LearningRepo } from "./LearningRepo.ts"
import type { ObjectiveColumns, PreparedQuestion, StoredObjective, StoredSubject } from "./LearningRepo.ts"
import { answeredText, HINTED_CARD, MARKED_CARD, REASKED_CARD, unansweredCard } from "./text.ts"

// What the board's learning tools do (HE-128, docs/plan/16-learning.md, "The board tools"): `learning_get` (`brief`),
// `learning_set` (`set`), `quiz_ask` (`ask`), `quiz_mark` (`mark`), `learning_finish` (`finish`) and HE-134's
// `quiz_prepare` (`prepare`: a question the subject's builder hands over for the thread to ask), each but `set` on
// the subject of the learning thread that calls it; and the answers given on a question's card (`answered`, registered
// with `Questions`). The agent judges answers; what they add up to is `decide`'s, so a subject is known only when the
// rule says so. Everything refuses while the `learning` experiment is off.

/** Why a learning tool refused: what the agent is told. */
export class QuizRefused extends Schema.TaggedError<QuizRefused, { readonly brand: unique symbol }>()("QuizRefused", { message: Schema.String }) {}

const refuse = (message: string) => Effect.fail(new QuizRefused({ message }))

/** What the quiz tools tell an agent that isn't in a learning thread. */
export const NOT_A_LEARNING_THREAD = (tool: string) =>
  `${tool} is for a learning subject's own thread (made from a Learn page), and this task isn't one. ` +
  "To register a subject's objectives from another task, use learning_set with the subject's name."

/** How many of the last questions `learning_get` gives. */
export const LAST_QUESTIONS = 10

/** The most options a Pick question can have: the card's question has the hint and "I don't know" after them. */
export const MAX_PICK_OPTIONS = MAX_OPTIONS - 2

/** `O3` (or `o3`, `3`) as its number; null for anything else. So `Q3`, a prepared question's `P3`, and `C3`, a question on the guide (HE-137). */
export const numberOf = (letter: "O" | "Q" | "P" | "C", ref: string): number | null => {
  const m = new RegExp(`^${letter}?(\\d+)$`, "i").exec(ref.trim())
  const n = m?.[1] === undefined ? Number.NaN : Number.parseInt(m[1], 10)
  return Number.isSafeInteger(n) && n > 0 ? n : null
}

/** An objective as `learning_set` is given it: by its id to change one, without to add one. */
export interface ObjectiveInput {
  readonly id?: string | undefined
  readonly text?: string | undefined
  readonly core?: boolean | undefined
  readonly refs?: ReadonlyArray<string> | undefined
  readonly kinds?: ReadonlyArray<QuestionKind> | undefined
  readonly check?: string | null | undefined
  readonly retired?: boolean | undefined
}

export interface SetInput {
  /** The subject's name: the caller's own subject by default, in a learning thread. */
  readonly subject?: string | undefined
  readonly guide?: string | null | undefined
  readonly commit?: string | null | undefined
  readonly objectives?: ReadonlyArray<ObjectiveInput> | undefined
}

/** A question whole, as `quiz_prepare` takes it, and `quiz_ask` when it isn't given a prepared one (`kind`, `prompt` and `expected` are needed). */
export interface PrepareInput {
  readonly objectives?: ReadonlyArray<string> | undefined
  readonly kind?: QuestionKind | undefined
  readonly prompt?: string | undefined
  readonly options?: ReadonlyArray<string> | undefined
  readonly starter?: string | undefined
  readonly language?: string | undefined
  readonly expected?: string | undefined
  readonly check?: string | undefined
  readonly final?: boolean | undefined
  readonly commit?: string | undefined
}

export interface AskInput extends PrepareInput {
  /** HE-134: a question handed to the board with `quiz_prepare` (`P3`), asked as it was prepared: nothing else is given with it. */
  readonly prepared?: string | undefined
}

/** How many of the prepared questions not asked yet `learning_get` gives (the latest). */
export const LAST_PREPARED = 10

export interface HintInput {
  readonly hint: string
}

/** What a run that leaves a question's card waiting needs attention for: `Q3 · predict: <its first line>`. */
const attentionOf = (q: Pick<QuizQuestion, "number" | "kind" | "final" | "prompt">): string =>
  `${qid(q)} · ${q.final ? "Final task" : q.kind}: ${firstLine(q.prompt)}`

export interface MarkInput {
  readonly question?: string | undefined
  readonly mark: Mark
  readonly feedback?: string | undefined
  readonly hinted?: boolean | undefined
  /** What the user answered, when it came as a message rather than on the card. */
  readonly answer?: string | undefined
  /** The user contested the mark of a marked question: it's marked again. */
  readonly contested?: boolean | undefined
  /** With `contested`: the answer key, corrected. */
  readonly expected?: string | undefined
}

export interface FinishInput {
  readonly summary?: string | undefined
  readonly paused?: boolean | undefined
}

const blank = (s: string | null | undefined): string | null => {
  const t = s?.trim() ?? ""
  return t === "" ? null : t
}

const oid = (o: Pick<StoredObjective, "number">) => `O${o.number}`
const qid = (q: Pick<QuizQuestion, "number">) => `Q${q.number}`
const pid = (p: Pick<PreparedQuestion, "number">) => `P${p.number}`

/** A prompt's first line, cut short: what a card's run needs attention for, and how a prepared question is listed. */
const firstLine = (prompt: string): string => {
  const line = prompt.split("\n").find((l) => l.trim() !== "") ?? prompt
  return line.length > 120 ? `${line.slice(0, 119)}…` : line
}

/** Whether a question is waiting for its mark. */
const isOpen = (q: QuizQuestion) => q.mark === null

/** A subject's objectives and questions with the rule's decision. */
interface Judged {
  readonly subject: StoredSubject
  readonly objectives: ReadonlyArray<StoredObjective>
  readonly questions: ReadonlyArray<QuizQuestion>
  readonly decision: SubjectDecision<ObjectiveId, QuestionId>
}

/** What the rule still wants, as one sentence for the agent. */
const wants = (j: Judged): string => {
  const { decision } = j
  if (decision.known) return "Every core objective is solid and the final task is passed: the subject is known. Finish it with learning_finish."
  const byId = new Map(j.objectives.map((o) => [o.id, o]))
  if (decision.missing.length > 0) {
    const names = decision.missing.flatMap((id) => {
      const o = byId.get(id)
      return o === undefined ? [] : [oid(o)]
    })
    return `Core objectives not solid yet: ${names.join(", ")}. Then the final task (quiz_ask with final: true), across the core objectives.`
  }
  if (j.objectives.every((o) => !o.core || o.retired)) return "The subject has no core objectives yet: register them with learning_set."
  return "Every core objective is solid: ask the final task (quiz_ask with final: true), across the core objectives."
}

/** The objectives of a subject, with their levels, as an agent reads them. */
const objectivesView = (j: Judged) =>
  j.objectives.map((o) => {
    const d = j.decision.objectives.get(o.id)
    return {
      id: oid(o),
      text: o.text,
      core: o.core,
      refs: o.refs,
      kinds: o.kinds,
      check: o.check,
      retired: o.retired,
      level: d?.level ?? "new",
      needs: d?.needs ?? null,
    }
  })

/** A question as an agent reads it: its answer key with it (the agent's own). */
const questionView = (j: Judged) => {
  const byId = new Map(j.objectives.map((o) => [o.id, oid(o)]))
  return (q: QuizQuestion) => ({
    id: qid(q),
    objectives: q.objectives.flatMap((id) => {
      const name = byId.get(id)
      return name === undefined ? [] : [name]
    }),
    kind: q.kind,
    final: q.final,
    prompt: q.prompt,
    options: q.options,
    starter: q.starter,
    language: q.language,
    expected: q.expected,
    check: q.check,
    commit: q.commit,
    asked_at: q.asked_at,
    answer: q.answer,
    hinted: q.hinted,
    mark: q.mark,
    feedback: q.feedback,
  })
}

/** The levels now, and what is left: what `quiz_mark` and `learning_finish` answer with. */
const levelsView = (j: Judged) => ({
  levels: j.decision.counts,
  objectives: objectivesView(j).map((o) => ({ id: o.id, level: o.level, needs: o.needs, core: o.core, retired: o.retired })),
  known: j.decision.known,
  wants: wants(j),
})

/** An objective's columns from what `learning_set` was given (a new one's text checked by the caller). */
const columnsOf = (o: ObjectiveInput): ObjectiveColumns => {
  const columns: { -readonly [K in keyof ObjectiveColumns]: ObjectiveColumns[K] } = {}
  const text = blank(o.text)
  if (text !== null) columns.text = text
  if (o.core !== undefined) columns.core = o.core
  if (o.refs !== undefined) columns.refs = o.refs.map((r) => r.trim()).filter((r) => r !== "")
  if (o.kinds !== undefined) columns.kinds = [...new Set(o.kinds)]
  if (o.check !== undefined) columns.check = blank(o.check)
  if (o.retired !== undefined) columns.retired = o.retired
  return columns
}

export interface QuizShape {
  /** `learning_get`: the thread's subject, its objectives with levels, the last questions, and what the rule still wants. */
  readonly brief: (thread: Task) => Effect.Effect<Readonly<Record<string, unknown>>, QuizRefused | Unavailable>
  /**
   * `learning_set`: changes or adds objectives of a subject of the caller's project, or of its profile's of no project
   * for a caller in none (its own, in a learning thread), its guide and commit.
   */
  readonly set: (caller: Task, input: SetInput) => Effect.Effect<Readonly<Record<string, unknown>>, QuizRefused | Unavailable>
  /**
   * `quiz_ask`: records a question on the thread's subject (given whole, or one prepared: HE-134) and opens its card in
   * the thread (once per call). The question's `Q<n>`, and its card's text, for the run's attention.
   */
  readonly ask: (thread: Task, callId: string, input: AskInput) => Effect.Effect<{ readonly id: string; readonly attention: string }, QuizRefused | Unavailable>
  /**
   * HE-134, `quiz_prepare`: keeps a question its subject's builder prepared, with its answer key, for the thread to ask
   * by its `P<n>` (`ask`'s `prepared`). Checked as `ask` checks one. Nothing is shown to the user.
   */
  readonly prepare: (thread: Task, input: PrepareInput) => Effect.Effect<{ readonly id: string }, QuizRefused | Unavailable>
  /**
   * `quiz_hint`: the open question's card opened again with the hint the user asked for (after their message, in the
   * agent's turn on it); its answer counts as hinted. Its `Q<n>`, and the card's text, for the run's attention.
   */
  readonly hint: (
    thread: Task,
    callId: string,
    input: HintInput,
  ) => Effect.Effect<{ readonly id: string; readonly attention: string }, QuizRefused | Unavailable>
  /**
   * HE-137: after the agent's turn took in a message that was no answer (a question on the guide, answered with
   * `guide_answer`), the open question's card can't be answered any more (the conversation moved on): it's opened
   * again, as it was (its hint with it). Its `Q<n>` and the card's text for the run's attention; null when no question
   * waits for an answer.
   */
  readonly reopen: (thread: Task, callId: string) => Effect.Effect<{ readonly id: string; readonly attention: string } | null, Unavailable>
  /** `quiz_mark`: marks the open question (or the one named, contested); the levels now. */
  readonly mark: (thread: Task, input: MarkInput) => Effect.Effect<Readonly<Record<string, unknown>>, QuizRefused | Unavailable>
  /** `learning_finish`: the subject known (refused while the rule says it isn't), or, `paused`, the sitting ended. */
  readonly finish: (thread: Task, input: FinishInput) => Effect.Effect<Readonly<Record<string, unknown>>, QuizRefused | Unavailable>
}

export class Quiz extends Context.Service<Quiz, QuizShape>()("huntaway-server/learning/Quiz") {
  static readonly layer = Layer.effect(
    Quiz,
    Effect.gen(function* () {
      const repo = yield* LearningRepo
      const db = yield* Db
      const events = yield* Events
      const settings = yield* HostSettings
      const threads = yield* Threads
      const store = yield* ThreadStore
      const readers = yield* ThreadReaders
      const questions = yield* Questions
      const random = yield* SecureRandom.SecureRandom
      const uuid = random.uuidV4().pipe(Effect.orDie)

      const on = Effect.flatMap(settings.get, (s) => (s.experiments?.includes("learning") === true ? Effect.void : Effect.fail(LEARNING_OFF)))

      const changed = (s: StoredSubject) =>
        events.emit({ type: "learning", profile_id: s.profile_id, project_id: s.project_id, subject_id: s.id, removed: false })

      const judge = Effect.fnUntraced(function* (subject: StoredSubject) {
        const objectives = yield* repo.objectives([subject.id])
        const asked = yield* repo.questions([subject.id])
        const j: Judged = { subject, objectives, questions: asked, decision: decide(objectives, asked) }
        return j
      })

      /** The subject of the learning thread `thread`, or the refusal for any other task. */
      const subjectOf = Effect.fnUntraced(function* (thread: Task, tool: string) {
        yield* on
        const found = thread.task_type === "learning" ? yield* repo.ofThread(thread.id) : null
        if (found === null) return yield* refuse(NOT_A_LEARNING_THREAD(tool))
        return found
      })

      /** The card's question opened in the thread: its request id. */
      const openCard = Effect.fnUntraced(function* (thread: TaskId, callId: string, q: QuizQuestion, objectives: ReadonlyArray<string>, hint?: string) {
        const card: QuizCard = {
          subject_id: q.subject_id,
          question_id: q.id,
          number: q.number,
          kind: q.kind,
          objectives,
          final: q.final,
          options: q.options,
          starter: q.starter,
          language: q.language,
          ...(hint === undefined ? {} : { hint }),
        }
        // Where a card isn't drawn as the quiz's (the phone, until phase 3), its text says the hint too.
        const question = hint === undefined ? q.prompt : `${q.prompt}\n\n**Hint:** ${hint}`
        const options = [...(q.options ?? []), QUIZ_HINT, QUIZ_DONT_KNOW].map((label) => ({ label }))
        const request: Omit<QuestionRequest, "id" | "resolution"> = {
          type: "question",
          questions: [{ id: QUESTION_ID, question, options, multi_select: false, allow_other: true }],
          metadata: { call_id: callId, [QUIZ_METADATA]: card },
        }
        const n = yield* threads.openRequest(thread, request).pipe(Effect.orDie)
        return legacyId(n)
      })

      /** Closes a question's card if it's still open (it was marked, or the sitting ended). */
      const closeCard = (thread: TaskId | null, q: QuizQuestion, resolution: RequestResolution) =>
        Effect.gen(function* () {
          if (thread === null || q.request_id === null) return
          const stored = yield* store.request(thread, q.request_id)
          if (stored === null || stored.request.resolution !== undefined) return
          yield* threads.resolveRequest(thread, q.request_id, resolution).pipe(Effect.ignore)
        })

      const hintFor = Effect.fn("Quiz.hint")(function* (thread: Task, callId: string, input: HintInput) {
        const subject = yield* subjectOf(thread, "quiz_hint")
        const j = yield* judge(subject)
        const open = j.questions.find(isOpen)
        if (open === undefined) return yield* refuse("No question is open to give a hint for: ask one with quiz_ask")
        if (open.answer !== null) return yield* refuse(`${qid(open)} is answered already: mark it with quiz_mark`)
        const hint = blank(input.hint)
        if (hint === null) return yield* refuse("quiz_hint needs the hint: one that doesn't give the answer away")
        // The card the user asked on is settled already; one still open (a hint the agent offered) is replaced.
        yield* closeCard(subject.task_id, open, HINTED_CARD)
        const objectives = open.objectives.flatMap((id) => {
          const o = j.objectives.find((x) => x.id === id)
          return o === undefined ? [] : [oid(o)]
        })
        const requestId = yield* openCard(thread.id, callId, open, objectives, hint)
        yield* db.tx(
          Effect.gen(function* () {
            yield* repo.updateQuestion(open.id, { hinted: true, request_id: requestId })
            yield* changed(subject)
          }),
        )
        return { id: qid(open), attention: attentionOf(open) }
      })

      const reopen = Effect.fn("Quiz.reopen")(function* (thread: Task, callId: string) {
        yield* on
        const subject = thread.task_type === "learning" ? yield* repo.ofThread(thread.id) : null
        if (subject === null) return null
        const j = yield* judge(subject)
        const open = j.questions.find(isOpen)
        if (open === undefined || open.answer !== null) return null
        const stored = open.request_id === null ? null : yield* store.request(thread.id, open.request_id)
        const answerable =
          stored !== null && stored.request.resolution === undefined && (stored.write_no === null || !(yield* readers.movedOn(thread.id, stored.write_no)))
        if (answerable) return { id: qid(open), attention: attentionOf(open) }
        const hint = stored === null ? undefined : quizCardOf(stored.request)?.hint
        yield* closeCard(subject.task_id, open, REASKED_CARD)
        const objectives = open.objectives.flatMap((id) => {
          const o = j.objectives.find((x) => x.id === id)
          return o === undefined ? [] : [oid(o)]
        })
        const requestId = yield* openCard(thread.id, callId, open, objectives, hint)
        yield* db.tx(
          Effect.gen(function* () {
            yield* repo.updateQuestion(open.id, { request_id: requestId })
            yield* changed(subject)
          }),
        )
        return { id: qid(open), attention: attentionOf(open) }
      })

      const brief = Effect.fn("Quiz.brief")(function* (thread: Task) {
        const j = yield* judge(yield* subjectOf(thread, "learning_get"))
        const s = j.subject
        const view = questionView(j)
        const open = j.questions.find(isOpen)
        const marked = j.questions.filter((q) => q.mark !== null && q.mark !== "unanswered").length
        const names = new Map(j.objectives.map((o) => [o.id, oid(o)]))
        // HE-134: what the builder prepared and the thread hasn't asked, without the answer keys: the thread reads one's
        // only once it's asked (in `questions`).
        const waiting = (yield* repo.prepared(s.id)).filter((p) => p.question_id === null).slice(-LAST_PREPARED)
        const recent = j.questions.slice(-RULE.rest)
        const resting = [...new Set(recent.flatMap((q) => q.objectives))].flatMap((id) => {
          const o = j.objectives.find((x) => x.id === id)
          return o === undefined ? [] : [oid(o)]
        })
        return {
          subject: {
            name: s.name,
            scope: s.scope,
            // HE-135: false for a subject of no project, which has no repository: the skills say what changes.
            project: s.project_id !== null,
            guide: s.guide,
            commit: s.commit,
            status: s.status,
            known_at: s.known_at,
            summary: s.summary,
          },
          objectives: objectivesView(j),
          questions: j.questions.slice(-LAST_QUESTIONS).map(view),
          asked: j.questions.length,
          open: open === undefined ? null : qid(open),
          prepared: waiting.map((p) => ({
            id: pid(p),
            objectives: p.objectives.flatMap((id) => names.get(id) ?? []),
            kind: p.kind,
            final: p.final,
            prompt: firstLine(p.prompt),
          })),
          rule: {
            levels: j.decision.counts,
            known: j.decision.known,
            final_passed: j.decision.final === null ? null : qid({ number: j.questions.find((q) => q.id === j.decision.final)?.number ?? 0 }),
            resting,
            placement: marked >= RULE.placement.min ? "done" : `due: ${RULE.placement.min} to ${RULE.placement.max} quick questions across the core objectives`,
            numbers: { correct: RULE.correct, kinds: RULE.kinds, applied: RULE.applied, apart: RULE.apart, rest: RULE.rest, final: RULE.final },
          },
          wants: wants(j),
        }
      })

      /**
       * The subject `learning_set` names: the caller's own (a learning thread), or by name one of its project's, or
       * (HE-135) for a caller in no project one of its profile's subjects of no project.
       */
      const named = Effect.fnUntraced(function* (caller: Task, name: string | null) {
        const own = caller.task_type === "learning" ? yield* repo.ofThread(caller.id) : null
        if (name === null || (own !== null && own.name.toLowerCase() === name.toLowerCase())) {
          if (own !== null) return own
          return yield* refuse("learning_set needs the subject: its name, as on the Learn page")
        }
        const project: ProjectId | null = caller.project_id
        const found = yield* repo.byName(caller.profile_id, project, name)
        if (found === null) {
          const all = (yield* repo.subjects(project === null ? { profile: caller.profile_id, alone: true } : { project })).map((s) => `"${s.name}"`)
          return yield* refuse(
            (project === null ? `The profile has no subject of no project named "${name}"` : `The project has no subject named "${name}"`) +
              (all.length === 0 ? "" : ` (it has ${all.join(", ")})`) +
              `. Subjects are made from ${project === null ? "the profile's" : "the project's"} Learn page (New subject), which starts the subject's own thread: its agent registers them there.`,
          )
        }
        return found
      })

      const set = Effect.fn("Quiz.set")(function* (caller: Task, input: SetInput) {
        yield* on
        const subject = yield* named(caller, blank(input.subject))
        const now = yield* nowTimestamp
        const given = input.objectives ?? []
        const made = yield* db.tx(
          Effect.gen(function* () {
            // Only the objectives there before the call are changed; the call's new ones with their ids are added
            // first, then those without, numbered after every id taken (so one can't take an id another names).
            const before = new Map((yield* repo.objectives([subject.id])).map((o) => [o.number, o]))
            const seen = new Set<number>()
            const withIds: Array<{ readonly o: ObjectiveInput; readonly n: number }> = []
            const unnamed: Array<ObjectiveInput> = []
            for (const o of given) {
              if (o.id === undefined) {
                unnamed.push(o)
                continue
              }
              const n = numberOf("O", o.id)
              if (n === null) return yield* refuse(`"${o.id}" isn't an objective's id: they're O1, O2…`)
              if (seen.has(n)) return yield* refuse(`O${n} is given twice`)
              seen.add(n)
              withIds.push({ o, n })
            }
            const added: Array<StoredObjective> = []
            const updated: Array<string> = []
            const add = Effect.fnUntraced(function* (o: ObjectiveInput, n: number | null) {
              const text = blank(o.text)
              if (text === null) return yield* refuse(`${n === null ? "A new objective" : `O${n}, a new objective,`} needs its text`)
              const c = columnsOf(o)
              const row = yield* repo.insertObjective(
                {
                  id: ObjectiveId.make(yield* uuid),
                  subject_id: subject.id,
                  ...(n === null ? {} : { number: n }),
                  text,
                  core: c.core ?? true,
                  refs: c.refs ?? [],
                  kinds: c.kinds ?? [],
                  check: c.check ?? null,
                  retired: c.retired ?? false,
                },
                now,
              )
              added.push(row)
              return row
            })
            for (const { o, n } of withIds) {
              const was = before.get(n)
              if (was === undefined) yield* add(o, n)
              else {
                yield* repo.updateObjective(was.id, columnsOf(o), now)
                updated.push(oid(was))
              }
            }
            for (const o of unnamed) yield* add(o, null)
            const guide = input.guide === undefined ? undefined : blank(input.guide)
            const commit = input.commit === undefined ? undefined : blank(input.commit)
            yield* repo.updateSubject(subject.id, { guide, commit }, now)
            yield* changed(subject)
            return { added: added.toSorted((a, b) => a.number - b.number).map(oid), updated }
          }),
        )
        const j = yield* judge((yield* repo.subject(subject.id)) ?? subject)
        return {
          subject: j.subject.name,
          guide: j.subject.guide,
          commit: j.subject.commit,
          added: made.added,
          updated: made.updated,
          objectives: objectivesView(j),
        }
      })

      /** The objectives a question is on, by `O<n>`, checked: none retired or unknown. */
      const objectivesFor = Effect.fnUntraced(function* (j: Judged, refs: ReadonlyArray<string>, final: boolean, tool: string) {
        const live = j.objectives.filter((o) => !o.retired)
        if (refs.length === 0) {
          if (!final) return yield* refuse(`${tool} needs the objectives the question tests (O1, O2…)`)
          const core = live.filter((o) => o.core)
          if (core.length === 0) return yield* refuse("The subject has no core objectives for a final task: register them with learning_set")
          return core
        }
        const found: Array<StoredObjective> = []
        for (const ref of refs) {
          const n = numberOf("O", ref)
          const o = n === null ? undefined : j.objectives.find((x) => x.number === n)
          if (o === undefined)
            return yield* refuse(`The subject has no objective ${ref} (it has ${j.objectives.map(oid).join(", ") || "none: register them with learning_set"})`)
          if (o.retired) return yield* refuse(`${oid(o)} is retired`)
          if (!found.includes(o)) found.push(o)
        }
        return found
      })

      /** A question given whole (to `quiz_ask` or `quiz_prepare`), checked against its kind and the subject: what's recorded of it. */
      const checked = Effect.fnUntraced(function* (j: Judged, input: PrepareInput, tool: string) {
        const final = input.final ?? false
        const objectives = yield* objectivesFor(j, input.objectives ?? [], final, tool)
        const kind = input.kind
        if (kind === undefined) return yield* refuse(`${tool} needs the question's kind`)
        const prompt = blank(input.prompt)
        if (prompt === null) return yield* refuse(`${tool} needs the question's prompt`)
        const expected = blank(input.expected)
        if (expected === null) return yield* refuse(`${tool} needs expected: the answer you established from the repository before asking`)
        const options = (input.options ?? []).map((o) => o.trim())
        if (kind === "pick") {
          if (options.length < 2) return yield* refuse("A Pick question needs its options (two at least)")
          if (options.length > MAX_PICK_OPTIONS) return yield* refuse(`A Pick question has ${MAX_PICK_OPTIONS} options at most`)
          if (options.some((o) => o === "")) return yield* refuse("Each of a Pick question's options needs its text")
          if (new Set(options).size !== options.length) return yield* refuse("A Pick question's options must all be different")
          if (options.some((o) => o === QUIZ_HINT || o === QUIZ_DONT_KNOW)) {
            return yield* refuse(`"${QUIZ_HINT}" and "${QUIZ_DONT_KNOW}" are the card's own: a Pick option can't be either`)
          }
          if (input.starter !== undefined) return yield* refuse("A Pick question has options, not starter code")
        } else if (options.length > 0) return yield* refuse(`Only a Pick question has options (this one is ${kind})`)
        const starter = input.starter === undefined || input.starter.trim() === "" ? null : input.starter
        return {
          objectives,
          kind,
          final,
          prompt,
          options: kind === "pick" ? options : null,
          starter,
          language: starter === null ? null : blank(input.language),
          expected,
          check: blank(input.check),
          commit: blank(input.commit) ?? j.subject.commit,
        }
      })

      /** HE-134: the prepared question `quiz_ask` names, as it's recorded: not asked before, on objectives that are still the subject's. */
      const preparedFor = Effect.fnUntraced(function* (j: Judged, ref: string, input: AskInput) {
        const all = yield* repo.prepared(j.subject.id)
        const n = numberOf("P", ref)
        const p = n === null ? undefined : all.find((x) => x.number === n)
        if (p === undefined) {
          const waiting = all.filter((x) => x.question_id === null).map(pid)
          return yield* refuse(
            `The subject has no prepared question ${ref}` +
              (waiting.length === 0 ? ": one is prepared with quiz_prepare" : ` (not asked yet: ${waiting.join(", ")})`),
          )
        }
        if (p.question_id !== null) {
          const was = j.questions.find((q) => q.id === p.question_id)
          return yield* refuse(`${pid(p)} was asked already${was === undefined ? "" : `, as ${qid(was)}`}: a prepared question is asked once`)
        }
        const given = [input.kind, input.prompt, input.expected, input.options, input.starter, input.language, input.check, input.objectives]
        if (given.some((v) => v !== undefined)) {
          return yield* refuse("With prepared, quiz_ask takes nothing else: the question is asked as it was prepared")
        }
        const objectives = p.objectives.flatMap((id) => j.objectives.find((o) => o.id === id) ?? [])
        const retired = objectives.filter((o) => o.retired)
        if (retired.length > 0) return yield* refuse(`${pid(p)} tests ${retired.map(oid).join(", ")}, retired since it was prepared: have another prepared`)
        if (objectives.length === 0) return yield* refuse(`${pid(p)} tests no objective the subject has now: have another prepared`)
        const { kind, final, prompt, options, starter, language, expected, check, commit } = p
        return { objectives, kind, final, prompt, options, starter, language, expected, check, commit, prepared: p.id }
      })

      const ask = Effect.fn("Quiz.ask")(function* (thread: Task, callId: string, input: AskInput) {
        const subject = yield* subjectOf(thread, "quiz_ask")
        const j = yield* judge(subject)
        const open = j.questions.find(isOpen)
        if (open !== undefined) {
          return yield* refuse(`${qid(open)} is still open: mark it with quiz_mark first (unanswered, if the user moved on without answering it)`)
        }
        const ref = blank(input.prepared)
        const { objectives, prepared, ...question } =
          ref === null ? { ...(yield* checked(j, input, "quiz_ask")), prepared: null } : yield* preparedFor(j, ref, input)
        const now = yield* nowTimestamp
        const asked = yield* db.tx(
          Effect.gen(function* () {
            const q = yield* repo.insertQuestion(
              { id: QuestionId.make(yield* uuid), subject_id: subject.id, objectives: objectives.map((o) => o.id), ...question, request_id: null },
              now,
            )
            if (prepared !== null) yield* repo.askedPrepared(prepared, q.id)
            // A paused subject is being learnt again.
            if (subject.status === "paused") yield* repo.updateSubject(subject.id, { status: "learning" }, now)
            yield* changed(subject)
            return q
          }),
        )
        const requestId = yield* openCard(thread.id, callId, asked, objectives.map(oid))
        yield* repo.updateQuestion(asked.id, { request_id: requestId })
        return { id: qid(asked), attention: attentionOf(asked) }
      })

      const prepare = Effect.fn("Quiz.prepare")(function* (thread: Task, input: PrepareInput) {
        const subject = yield* subjectOf(thread, "quiz_prepare")
        const { objectives, ...question } = yield* checked(yield* judge(subject), input, "quiz_prepare")
        const now = yield* nowTimestamp
        const made = yield* db.tx(
          Effect.flatMap(uuid, (id) => repo.insertPrepared({ id, subject_id: subject.id, objectives: objectives.map((o) => o.id), ...question }, now)),
        )
        return { id: pid(made) }
      })

      /** The question `quiz_mark` marks: the one named, else the open one. */
      const markedOne = Effect.fnUntraced(function* (j: Judged, ref: string | null, contested: boolean) {
        if (ref === null) {
          const open = j.questions.find(isOpen)
          if (open === undefined) {
            return yield* refuse(
              "No question is open: name the question (Q3) to change a mark the user contested, with contested: true, or ask one with quiz_ask",
            )
          }
          return open
        }
        const n = numberOf("Q", ref)
        const q = n === null ? undefined : j.questions.find((x) => x.number === n)
        if (q === undefined) return yield* refuse(`The subject has no question ${ref}`)
        if (!isOpen(q) && !contested) {
          return yield* refuse(`${qid(q)} isn't open: it's marked ${q.mark ?? ""} already. To change a mark the user contested, give contested: true`)
        }
        return q
      })

      const mark = Effect.fn("Quiz.mark")(function* (thread: Task, input: MarkInput) {
        const subject = yield* subjectOf(thread, "quiz_mark")
        const before = yield* judge(subject)
        const contested = input.contested ?? false
        const q = yield* markedOne(before, blank(input.question), contested)
        const now = yield* nowTimestamp
        const answer = blank(input.answer)
        const expected = blank(input.expected)
        if (expected !== null && !contested) return yield* refuse("expected is corrected only for a mark the user contested (contested: true)")
        yield* db.tx(
          Effect.gen(function* () {
            yield* repo.updateQuestion(q.id, {
              mark: input.mark,
              feedback: blank(input.feedback) ?? q.feedback,
              hinted: q.hinted || (input.hinted ?? false),
              ...(answer !== null && q.answer === null ? { answer, answered_at: now } : {}),
              ...(expected === null ? {} : { expected }),
              marked_at: now,
            })
            yield* changed(subject)
          }),
        )
        yield* closeCard(subject.task_id, q, input.mark === "unanswered" ? unansweredCard : MARKED_CARD)
        const after = yield* judge(subject)
        const moved = q.objectives.flatMap((id) => {
          const o = after.objectives.find((x) => x.id === id)
          const was = before.decision.objectives.get(id)?.level ?? "new"
          const is = after.decision.objectives.get(id)?.level ?? "new"
          return o === undefined ? [] : [{ id: oid(o), was, is }]
        })
        return { question: qid(q), mark: input.mark, applied: isApplied(q.kind), moved, ...levelsView(after) }
      })

      const finish = Effect.fn("Quiz.finish")(function* (thread: Task, input: FinishInput) {
        const subject = yield* subjectOf(thread, "learning_finish")
        const j = yield* judge(subject)
        const summary = blank(input.summary)
        const now = yield* nowTimestamp
        if (input.paused === true) {
          // The sitting ends: an open question counts for nothing, and its card closes.
          const open = j.questions.filter(isOpen)
          yield* db.tx(
            Effect.gen(function* () {
              for (const q of open) yield* repo.updateQuestion(q.id, { mark: "unanswered", marked_at: now })
              yield* repo.updateSubject(subject.id, { status: "paused", ...(summary === null ? {} : { summary }) }, now)
              yield* changed(subject)
            }),
          )
          for (const q of open) yield* closeCard(subject.task_id, q, unansweredCard)
          return { status: "paused", ...levelsView(yield* judge(subject)) }
        }
        if (!j.decision.known) return yield* refuse(`The subject isn't known yet. ${wants(j)}`)
        if (summary === null) return yield* refuse("learning_finish needs the summary: what the user knows, what took several tries, what to learn next")
        yield* db.tx(
          Effect.gen(function* () {
            yield* repo.updateSubject(subject.id, { status: "known", known_at: now, summary }, now)
            yield* changed(subject)
          }),
        )
        return { status: "known", ...levelsView(yield* judge(subject)) }
      })

      /** An answer on a question's card: what the agent is told, and what's recorded once it's sent. */
      const answered = (thread: TaskId, request: QuestionRequest, given: { readonly choices: ReadonlyArray<string>; readonly text: string | null }) =>
        Effect.gen(function* () {
          const card = quizCardOf(request)
          const q = card === null ? null : yield* repo.question(card.question_id)
          const number = card?.number ?? q?.number ?? 0
          const hint = given.choices.includes(QUIZ_HINT)
          const dontKnow = given.choices.includes(QUIZ_DONT_KNOW)
          const answer = dontKnow ? QUIZ_DONT_KNOW : [...given.choices, ...(given.text === null ? [] : [given.text])].join("\n")
          const text = answeredText(number, hint ? "hint" : dontKnow ? "dont_know" : { answer })
          const record = Effect.gen(function* () {
            if (q === null) return
            const subject = yield* repo.subject(q.subject_id)
            // A hint asked for: the answer counts as hinted. The agent gives the hint and opens the card again
            // (`quiz_hint`), in the turn that reads this message, so the card comes after it in the thread.
            if (hint) yield* repo.updateQuestion(q.id, { hinted: true })
            else yield* repo.updateQuestion(q.id, { answer, answered_at: yield* nowTimestamp })
            if (subject !== null) yield* changed(subject)
          })
          return { text, record }
        })

      yield* questions.onQuizAnswer(answered)

      return Quiz.of({ brief, set, ask, prepare, hint: hintFor, reopen, mark, finish })
    }),
  )
}

/** The refusals and the experiment's switch as the agent is told them. */
export const quizMessage = (e: QuizRefused | Unavailable): string => (e._tag === "QuizRefused" ? e.message : e.reason)
