import { Context, Effect, Layer, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { isApplied, ObjectiveId, QUIZ_DONT_KNOW, QUIZ_HINT, QUIZ_METADATA, QuestionId, quizCardOf } from "@huntaway/contracts"
import type { Mark, QuestionKind, QuestionRequest, QuizCard, QuizQuestion, RequestResolution, Task, TaskId, Unavailable } from "@huntaway/contracts"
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
import { learningEnabled, learningEvent } from "./Learning.ts"
import { LearningRepo } from "./LearningRepo.ts"
import type { ObjectiveColumns, PreparedQuestion, StoredObjective, StoredSubject } from "./LearningRepo.ts"
import { answeredText, HINTED_CARD, MARKED_CARD, REASKED_CARD, unansweredCard } from "./text.ts"

export class QuizRefused extends Schema.TaggedError<QuizRefused, { readonly brand: unique symbol }>()("QuizRefused", { message: Schema.String }) {}
const refuse = (message: string) => Effect.fail(new QuizRefused({ message }))

export const NOT_A_LEARNING_THREAD = (tool: string) =>
  `${tool} is for a learning subject's own thread (made from a Learn page), and this task isn't one. ` +
  "To register a subject's objectives from another task, use learning_set with the subject's name."

export const LAST_QUESTIONS = 10
export const MAX_PICK_OPTIONS = MAX_OPTIONS - 2
export const LAST_PREPARED = 10

export const numberOf = (letter: "O" | "Q" | "P" | "C", ref: string): number | null => {
  const m = new RegExp(`^${letter}?(\\d+)$`, "i").exec(ref.trim())
  const n = m?.[1] === undefined ? Number.NaN : Number.parseInt(m[1], 10)
  return Number.isSafeInteger(n) && n > 0 ? n : null
}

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
  readonly subject?: string | undefined
  readonly guide?: string | null | undefined
  readonly commit?: string | null | undefined
  readonly objectives?: ReadonlyArray<ObjectiveInput> | undefined
}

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
  readonly prepared?: string | undefined
}

export interface HintInput {
  readonly hint: string
}

export interface MarkInput {
  readonly question?: string | undefined
  readonly mark: Mark
  readonly feedback?: string | undefined
  readonly hinted?: boolean | undefined
  readonly answer?: string | undefined
  readonly contested?: boolean | undefined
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
const isOpen = (q: QuizQuestion) => q.mark === null
const firstLine = (prompt: string): string => {
  const line = prompt.split("\n").find((l) => l.trim() !== "") ?? prompt
  return line.length > 120 ? `${line.slice(0, 119)}…` : line
}
const attentionOf = (q: Pick<QuizQuestion, "number" | "kind" | "final" | "prompt">): string =>
  `${qid(q)} · ${q.final ? "Final task" : q.kind}: ${firstLine(q.prompt)}`

interface Judged {
  readonly subject: StoredSubject
  readonly objectives: ReadonlyArray<StoredObjective>
  readonly questions: ReadonlyArray<QuizQuestion>
  readonly decision: SubjectDecision<ObjectiveId, QuestionId>
}

const mapOids = (j: Judged, ids: ReadonlyArray<ObjectiveId>) =>
  ids.flatMap((id) => {
    const o = j.objectives.find((x) => x.id === id)
    return o === undefined ? [] : [oid(o)]
  })

const wants = (j: Judged): string => {
  if (j.decision.known) return "Every core objective is solid and the final task is passed: the subject is known. Finish it with learning_finish."
  if (j.decision.missing.length > 0)
    return `Core objectives not solid yet: ${mapOids(j, j.decision.missing).join(", ")}. Then the final task (quiz_ask with final: true), across the core objectives.`
  if (j.objectives.every((o) => !o.core || o.retired)) return "The subject has no core objectives yet: register them with learning_set."
  return "Every core objective is solid: ask the final task (quiz_ask with final: true), across the core objectives."
}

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

const questionView = (j: Judged) => (q: QuizQuestion) => ({
  id: qid(q),
  objectives: mapOids(j, q.objectives),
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

const levelsView = (j: Judged) => ({
  levels: j.decision.counts,
  objectives: objectivesView(j).map(({ id, level, needs, core, retired }) => ({ id, level, needs, core, retired })),
  known: j.decision.known,
  wants: wants(j),
})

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

export class Quiz extends Context.Service<Quiz>()("huntaway-server/learning/Quiz", {
  make: Effect.gen(function* () {
    const repo = yield* LearningRepo
    const db = yield* Db
    const events = yield* Events
    const threads = yield* Threads
    const store = yield* ThreadStore
    const readers = yield* ThreadReaders
    const questions = yield* Questions
    const uuid = (yield* SecureRandom.SecureRandom).uuidV4().pipe(Effect.orDie)
    const on = learningEnabled(yield* HostSettings)
    const changed = (s: StoredSubject) => events.emit(learningEvent(s))

    const judge = Effect.fnUntraced(function* (subject: StoredSubject): Effect.fn.Return<Judged> {
      const [objectives, asked] = [yield* repo.objectives([subject.id]), yield* repo.questions([subject.id])]
      return { subject, objectives, questions: asked, decision: decide(objectives, asked) }
    })

    const subjectOf = Effect.fnUntraced(function* (thread: Task, tool: string) {
      yield* on
      const found = thread.task_type === "learning" ? yield* repo.ofThread(thread.id) : null
      return found === null ? yield* refuse(NOT_A_LEARNING_THREAD(tool)) : found
    })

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
      const question = hint === undefined ? q.prompt : `${q.prompt}\n\n**Hint:** ${hint}`
      const options = [...(q.options ?? []), QUIZ_HINT, QUIZ_DONT_KNOW].map((label) => ({ label }))
      const request: Omit<QuestionRequest, "id" | "resolution"> = {
        type: "question",
        questions: [{ id: QUESTION_ID, question, options, multi_select: false, allow_other: true }],
        metadata: { call_id: callId, [QUIZ_METADATA]: card },
      }
      return legacyId(yield* threads.openRequest(thread, request).pipe(Effect.orDie))
    })

    const closeCard = Effect.fnUntraced(function* (thread: TaskId | null, q: QuizQuestion, resolution: RequestResolution) {
      if (thread === null || q.request_id === null) return
      const stored = yield* store.request(thread, q.request_id)
      if (stored !== null && stored.request.resolution === undefined) yield* threads.resolveRequest(thread, q.request_id, resolution).pipe(Effect.ignore)
    })

    const replaceCard = Effect.fnUntraced(function* (
      thread: Task,
      callId: string,
      j: Judged,
      open: QuizQuestion,
      closeWith: RequestResolution,
      hint: string | undefined,
      markHinted: boolean,
    ) {
      yield* closeCard(j.subject.task_id, open, closeWith)
      const requestId = yield* openCard(thread.id, callId, open, mapOids(j, open.objectives), hint)
      yield* db.tx(
        Effect.andThen(repo.updateQuestion(open.id, markHinted ? { hinted: true, request_id: requestId } : { request_id: requestId }), changed(j.subject)),
      )
      return { id: qid(open), attention: attentionOf(open) }
    })

    const hintFor = Effect.fn("Quiz.hint")(function* (thread: Task, callId: string, input: HintInput) {
      const j = yield* judge(yield* subjectOf(thread, "quiz_hint"))
      const open = j.questions.find(isOpen)
      if (open === undefined) return yield* refuse("No question is open to give a hint for: ask one with quiz_ask")
      if (open.answer !== null) return yield* refuse(`${qid(open)} is answered already: mark it with quiz_mark`)
      const hint = blank(input.hint)
      if (hint === null) return yield* refuse("quiz_hint needs the hint: one that doesn't give the answer away")
      return yield* replaceCard(thread, callId, j, open, HINTED_CARD, hint, true)
    })

    const reopen = Effect.fn("Quiz.reopen")(function* (thread: Task, callId: string) {
      yield* on
      const subject = thread.task_type === "learning" ? yield* repo.ofThread(thread.id) : null
      if (subject === null) return null
      const j = yield* judge(subject)
      const open = j.questions.find(isOpen)
      if (open === undefined || open.answer !== null) return null
      const stored = open.request_id === null ? null : yield* store.request(thread.id, open.request_id)
      if (stored !== null && stored.request.resolution === undefined && (stored.write_no === null || !(yield* readers.movedOn(thread.id, stored.write_no))))
        return { id: qid(open), attention: attentionOf(open) }
      const hint = stored === null ? undefined : quizCardOf(stored.request)?.hint
      return yield* replaceCard(thread, callId, j, open, REASKED_CARD, hint, false)
    })

    const brief = Effect.fn("Quiz.brief")(function* (thread: Task): Effect.fn.Return<Readonly<Record<string, unknown>>, QuizRefused | Unavailable> {
      const j = yield* judge(yield* subjectOf(thread, "learning_get"))
      const s = j.subject
      const open = j.questions.find(isOpen)
      const marked = j.questions.filter((q) => q.mark !== null && q.mark !== "unanswered").length
      const waiting = (yield* repo.prepared(s.id)).filter((p) => p.question_id === null).slice(-LAST_PREPARED)
      return {
        subject: {
          name: s.name,
          scope: s.scope,
          project: s.project_id !== null,
          guide: s.guide,
          commit: s.commit,
          status: s.status,
          known_at: s.known_at,
          summary: s.summary,
        },
        objectives: objectivesView(j),
        questions: j.questions.slice(-LAST_QUESTIONS).map(questionView(j)),
        asked: j.questions.length,
        open: open === undefined ? null : qid(open),
        prepared: waiting.map((p) => ({ id: pid(p), objectives: mapOids(j, p.objectives), kind: p.kind, final: p.final, prompt: firstLine(p.prompt) })),
        rule: {
          levels: j.decision.counts,
          known: j.decision.known,
          final_passed: j.decision.final === null ? null : qid({ number: j.questions.find((q) => q.id === j.decision.final)?.number ?? 0 }),
          resting: mapOids(j, [...new Set(j.questions.slice(-RULE.rest).flatMap((q) => q.objectives))]),
          placement: marked >= RULE.placement.min ? "done" : `due: ${RULE.placement.min} to ${RULE.placement.max} quick questions across the core objectives`,
          numbers: { correct: RULE.correct, kinds: RULE.kinds, applied: RULE.applied, apart: RULE.apart, rest: RULE.rest, final: RULE.final },
        },
        wants: wants(j),
      }
    })

    const named = Effect.fnUntraced(function* (caller: Task, name: string | null) {
      const own = caller.task_type === "learning" ? yield* repo.ofThread(caller.id) : null
      if (name === null || (own !== null && own.name.toLowerCase() === name.toLowerCase()))
        return own ?? (yield* refuse("learning_set needs the subject: its name, as on the Learn page"))
      const project = caller.project_id
      const found = yield* repo.byName(caller.profile_id, project, name)
      if (found !== null) return found
      const all = (yield* repo.subjects(project === null ? { profile: caller.profile_id, alone: true } : { project })).map((s) => `"${s.name}"`)
      return yield* refuse(
        (project === null ? `The profile has no subject of no project named "${name}"` : `The project has no subject named "${name}"`) +
          (all.length === 0 ? "" : ` (it has ${all.join(", ")})`) +
          `. Subjects are made from ${project === null ? "the profile's" : "the project's"} Learn page (New subject), which starts the subject's own thread: its agent registers them there.`,
      )
    })

    const set = Effect.fn("Quiz.set")(function* (
      caller: Task,
      input: SetInput,
    ): Effect.fn.Return<Readonly<Record<string, unknown>>, QuizRefused | Unavailable> {
      yield* on
      const subject = yield* named(caller, blank(input.subject))
      const now = yield* nowTimestamp
      const made = yield* db.tx(
        Effect.gen(function* () {
          const before = new Map((yield* repo.objectives([subject.id])).map((o) => [o.number, o]))
          const seen = new Set<number>()
          const withIds: Array<{ readonly o: ObjectiveInput; readonly n: number }> = []
          const unnamed: Array<ObjectiveInput> = []
          for (const o of input.objectives ?? []) {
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
          yield* repo.updateSubject(
            subject.id,
            { guide: input.guide === undefined ? undefined : blank(input.guide), commit: input.commit === undefined ? undefined : blank(input.commit) },
            now,
          )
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

    const objectivesFor = Effect.fnUntraced(function* (j: Judged, refs: ReadonlyArray<string>, final: boolean, tool: string) {
      if (refs.length === 0) {
        if (!final) return yield* refuse(`${tool} needs the objectives the question tests (O1, O2…)`)
        const core = j.objectives.filter((o) => !o.retired && o.core)
        return core.length === 0 ? yield* refuse("The subject has no core objectives for a final task: register them with learning_set") : core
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

    const checked = Effect.fnUntraced(function* (j: Judged, input: PrepareInput, tool: string) {
      const final = input.final ?? false
      const objectives = yield* objectivesFor(j, input.objectives ?? [], final, tool)
      const { kind } = input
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
        if (options.some((o) => o === QUIZ_HINT || o === QUIZ_DONT_KNOW))
          return yield* refuse(`"${QUIZ_HINT}" and "${QUIZ_DONT_KNOW}" are the card's own: a Pick option can't be either`)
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

    const preparedFor = Effect.fnUntraced(function* (j: Judged, ref: string, input: AskInput) {
      const all = yield* repo.prepared(j.subject.id)
      const n = numberOf("P", ref)
      const p = n === null ? undefined : all.find((x) => x.number === n)
      if (p === undefined) {
        const waiting = all.filter((x) => x.question_id === null).map(pid)
        return yield* refuse(
          `The subject has no prepared question ${ref}${waiting.length === 0 ? ": one is prepared with quiz_prepare" : ` (not asked yet: ${waiting.join(", ")})`}`,
        )
      }
      if (p.question_id !== null) {
        const was = j.questions.find((q) => q.id === p.question_id)
        return yield* refuse(`${pid(p)} was asked already${was === undefined ? "" : `, as ${qid(was)}`}: a prepared question is asked once`)
      }
      if ([input.kind, input.prompt, input.expected, input.options, input.starter, input.language, input.check, input.objectives].some((v) => v !== undefined))
        return yield* refuse("With prepared, quiz_ask takes nothing else: the question is asked as it was prepared")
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
      if (open !== undefined)
        return yield* refuse(`${qid(open)} is still open: mark it with quiz_mark first (unanswered, if the user moved on without answering it)`)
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
          if (subject.status === "paused") yield* repo.updateSubject(subject.id, { status: "learning" }, now)
          yield* changed(subject)
          return q
        }),
      )
      yield* repo.updateQuestion(asked.id, { request_id: yield* openCard(thread.id, callId, asked, objectives.map(oid)) })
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

    const markedOne = Effect.fnUntraced(function* (j: Judged, ref: string | null, contested: boolean) {
      if (ref === null) {
        const open = j.questions.find(isOpen)
        return (
          open ??
          (yield* refuse("No question is open: name the question (Q3) to change a mark the user contested, with contested: true, or ask one with quiz_ask"))
        )
      }
      const n = numberOf("Q", ref)
      const q = n === null ? undefined : j.questions.find((x) => x.number === n)
      if (q === undefined) return yield* refuse(`The subject has no question ${ref}`)
      if (!isOpen(q) && !contested)
        return yield* refuse(`${qid(q)} isn't open: it's marked ${q.mark ?? ""} already. To change a mark the user contested, give contested: true`)
      return q
    })

    const mark = Effect.fn("Quiz.mark")(function* (
      thread: Task,
      input: MarkInput,
    ): Effect.fn.Return<Readonly<Record<string, unknown>>, QuizRefused | Unavailable> {
      const subject = yield* subjectOf(thread, "quiz_mark")
      const before = yield* judge(subject)
      const contested = input.contested ?? false
      const q = yield* markedOne(before, blank(input.question), contested)
      const now = yield* nowTimestamp
      const answer = blank(input.answer)
      const expected = blank(input.expected)
      if (expected !== null && !contested) return yield* refuse("expected is corrected only for a mark the user contested (contested: true)")
      yield* db.tx(
        Effect.andThen(
          repo.updateQuestion(q.id, {
            mark: input.mark,
            feedback: blank(input.feedback) ?? q.feedback,
            hinted: q.hinted || (input.hinted ?? false),
            ...(answer !== null && q.answer === null ? { answer, answered_at: now } : {}),
            ...(expected === null ? {} : { expected }),
            marked_at: now,
          }),
          changed(subject),
        ),
      )
      yield* closeCard(subject.task_id, q, input.mark === "unanswered" ? unansweredCard : MARKED_CARD)
      const after = yield* judge(subject)
      const moved = q.objectives.flatMap((id) => {
        const o = after.objectives.find((x) => x.id === id)
        return o === undefined
          ? []
          : [{ id: oid(o), was: before.decision.objectives.get(id)?.level ?? "new", is: after.decision.objectives.get(id)?.level ?? "new" }]
      })
      return { question: qid(q), mark: input.mark, applied: isApplied(q.kind), moved, ...levelsView(after) }
    })

    const finish = Effect.fn("Quiz.finish")(function* (
      thread: Task,
      input: FinishInput,
    ): Effect.fn.Return<Readonly<Record<string, unknown>>, QuizRefused | Unavailable> {
      const subject = yield* subjectOf(thread, "learning_finish")
      const j = yield* judge(subject)
      const summary = blank(input.summary)
      const now = yield* nowTimestamp
      if (input.paused === true) {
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
      yield* db.tx(Effect.andThen(repo.updateSubject(subject.id, { status: "known", known_at: now, summary }, now), changed(subject)))
      return { status: "known", ...levelsView(yield* judge(subject)) }
    })

    yield* questions.onQuizAnswer((_thread, request, given) =>
      Effect.gen(function* () {
        const card = quizCardOf(request)
        const q = card === null ? null : yield* repo.question(card.question_id)
        const number = card?.number ?? q?.number ?? 0
        const hint = given.choices.includes(QUIZ_HINT)
        const dontKnow = given.choices.includes(QUIZ_DONT_KNOW)
        const answer = dontKnow ? QUIZ_DONT_KNOW : [...given.choices, ...(given.text === null ? [] : [given.text])].join("\n")
        return {
          text: answeredText(number, hint ? "hint" : dontKnow ? "dont_know" : { answer }),
          record: Effect.gen(function* () {
            if (q === null) return
            const subject = yield* repo.subject(q.subject_id)
            if (hint) yield* repo.updateQuestion(q.id, { hinted: true })
            else yield* repo.updateQuestion(q.id, { answer, answered_at: yield* nowTimestamp })
            if (subject !== null) yield* changed(subject)
          }),
        }
      }),
    )

    return { brief, set, ask, prepare, hint: hintFor, reopen, mark, finish }
  }),
}) {
  static readonly layer = Layer.effect(Quiz, Quiz.make)
}

export const quizMessage = (e: QuizRefused | Unavailable): string => (e._tag === "QuizRefused" ? e.message : e.reason)
