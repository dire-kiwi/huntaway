import { Clock, Context, Effect, FiberMap, FiberSet, Layer, Option, Result, Schema, Semaphore, Stream, SubscriptionRef } from "effect"
import type { Task, TaskId } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import type { Change } from "../platform/Changes.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { stackTitle } from "../prompts/stackTitle.ts"
import { stackedBelow, stackedOn, stackOf } from "../tasks/lanes.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound, Tasks } from "../tasks/Tasks.ts"
import { SideCalls } from "./SideCalls.ts"
import { StackTitleRepo } from "./StackTitleRepo.ts"
import { parseStackReply, stackInput } from "./stackTitles/text.ts"
import { taskAgentConfig, TitleModel } from "./TitleModel.ts"

export class StackInvalid extends Schema.TaggedError<StackInvalid, { readonly brand: unique symbol }>()("StackInvalid", {
  field: Schema.String,
  reason: Schema.String,
}) {}

export interface StackEdit {
  readonly title?: string | undefined
  readonly description?: string | undefined
  readonly regenerate?: boolean | undefined
}

type TaskChanged = Extract<Change, { readonly _tag: "TaskChanged" }>

interface Fields {
  readonly stack_title: string | null
  readonly stack_description: string | null
  readonly stack_pinned: boolean
  readonly stack_input: string | null
}
const NONE: Fields = { stack_title: null, stack_description: null, stack_pinned: false, stack_input: null }

export const STACK_DEBOUNCE_MS = 5_000
export const STACK_RESUME = "60 seconds"

const watched = (a: Task, b: Task) =>
  a.title !== b.title ||
  a.description !== b.description ||
  a.status !== b.status ||
  a.kind !== b.kind ||
  a.merges_into !== b.merges_into ||
  (a.start_from?.type === "task" ? a.start_from.task_id : null) !== (b.start_from?.type === "task" ? b.start_from.task_id : null)

const chars = (s: string) => Array.from(s).length
const blank = (s: string) => (s.trim() === "" ? null : s.trim())
const holds = (t: Task, input: string | null) => t.stack_title !== null || t.stack_description !== null || t.stack_pinned || input !== null
const fieldsOf = (t: Task, input: string | null): Fields => ({
  stack_title: t.stack_title,
  stack_description: t.stack_description,
  stack_pinned: t.stack_pinned,
  stack_input: input,
})

interface Busy {
  readonly timers: ReadonlySet<TaskId>
  readonly queued: ReadonlyMap<TaskId, boolean>
  readonly writing: number
}

export class StackTitles extends Context.Service<StackTitles>()("huntaway-server/agents/StackTitles", {
  make: Effect.gen(function* () {
    const tasks = yield* Tasks
    const repo = yield* TaskRepo
    const inputs = yield* StackTitleRepo
    const configs = yield* AgentConfigRepo
    const model = yield* TitleModel
    const sideCalls = yield* SideCalls
    const timers = yield* FiberMap.make<TaskId>()
    const writers = yield* FiberSet.make()
    const one = yield* Semaphore.make(1)
    const busy = yield* SubscriptionRef.make<Busy>({ timers: new Set(), queued: new Map(), writing: 0 })

    const rowsOf = Effect.fnUntraced(function* (t: Task) {
      const all = t.project_id === null ? yield* repo.list({ _tag: "Projectless", profile_id: t.profile_id }) : yield* repo.projectTasks(t.project_id)
      return all.filter((x) => x.kind === "task" && x.profile_id === t.profile_id && x.project_id === t.project_id)
    })

    const inputOf = Effect.fnUntraced(function* (id: TaskId) {
      return (yield* inputs.inputs([id])).get(id) ?? null
    })

    const write = Effect.fnUntraced(function* (id: TaskId, f: Fields) {
      const after = yield* tasks
        .change(id, () => ({ stack_title: f.stack_title, stack_description: f.stack_description, stack_pinned: f.stack_pinned }), Actor.board)
        .pipe(Effect.option)
      yield* inputs.setInput(id, f.stack_input)
      return Option.getOrNull(after)
    })

    const settle = Effect.fnUntraced(function* (t: Task, dropped: { fields: Fields | null } | null = null) {
      const rows = yield* rowsOf(t)
      const now = rows.find((x) => x.id === t.id) ?? t
      const st = stackOf(rows, now)
      if (st === null) {
        const input = yield* inputOf(now.id)
        if (holds(now, input)) {
          if (dropped !== null) dropped.fields = fieldsOf(now, input)
          yield* write(now.id, NONE)
        }
        return null
      }
      const held = yield* inputs.inputs(st.levels.map((x) => x.id))
      const others = st.levels.filter((x) => x.id !== st.bottom.id && holds(x, held.get(x.id) ?? null))
      if (others.length === 0) return st.bottom
      const from = [st.bottom, ...others].find((x) => x.stack_pinned) ?? (holds(st.bottom, held.get(st.bottom.id) ?? null) ? st.bottom : others[0])
      for (const x of others) yield* write(x.id, NONE)
      if (from === undefined || from.id === st.bottom.id) return st.bottom
      return (yield* write(st.bottom.id, fieldsOf(from, held.get(from.id) ?? null))) ?? st.bottom
    })

    const handOn = Effect.fnUntraced(function* (bottom: Task, dropped: { fields: Fields | null }) {
      if (dropped.fields === null || holds(bottom, yield* inputOf(bottom.id))) return bottom
      const t = (yield* write(bottom.id, dropped.fields)) ?? bottom
      dropped.fields = null
      return t
    })

    const ask = Effect.fnUntraced(function* (bottom: Task, config: AgentConfigRow | null, text: string) {
      const answer = yield* model.ask(config, stackTitle, text)
      if (answer.spent !== null) yield* sideCalls.record("title", bottom.id, config?.id ?? null, answer.spent)
      return Result.isSuccess(answer.reply) ? answer.reply.success : null
    })

    const generate = Effect.fnUntraced(function* (id: TaskId, force: boolean) {
      const t = yield* repo.get(id)
      const bottom = t === null ? null : yield* settle(t)
      if (bottom === null || bottom.stack_pinned) return
      const rows = yield* rowsOf(bottom)
      const st = stackOf(rows, bottom)
      if (st === null || (!force && st.levels.every((x) => x.status === "done"))) return
      const text = stackInput(rows, st.levels)
      if (!force && (yield* inputOf(bottom.id)) === text) return
      const config = yield* taskAgentConfig(configs, repo, bottom)
      let reply = yield* ask(bottom, config, text)
      let got = reply === null ? null : parseStackReply(reply)
      if (got === null) {
        reply = yield* ask(bottom, config, text)
        got = reply === null ? null : parseStackReply(reply)
      }
      if (got === null) {
        yield* Effect.logWarning(`task ${bottom.id}: no stack title in the model's reply`)
        return
      }
      const parsed = got
      const now = yield* repo.get(bottom.id)
      const still = now === null ? null : stackOf(yield* rowsOf(now), now)
      if (now === null || still === null || still.bottom.id !== now.id) {
        if (still !== null) yield* schedule(still.bottom.id)
        return
      }
      let saved = false
      yield* tasks
        .change(
          now.id,
          (x) => {
            saved = !x.stack_pinned
            return saved ? { stack_title: parsed.title, stack_description: parsed.description } : null
          },
          Actor.board,
        )
        .pipe(Effect.ignore)
      if (saved) yield* inputs.setInput(now.id, text)
    })

    const updateBusy = (f: (b: Busy) => Busy) => SubscriptionRef.update(busy, f)

    const enqueue = Effect.fnUntraced(function* (id: TaskId, force: boolean) {
      const fresh = yield* SubscriptionRef.modify(busy, (b): readonly [boolean, Busy] => {
        const was = b.queued.get(id)
        const queued = new Map(b.queued)
        queued.set(id, (was ?? false) || force)
        return [was === undefined, { ...b, queued }]
      })
      if (!fresh) return
      const work = Effect.gen(function* () {
        const f = yield* SubscriptionRef.modify(busy, (b): readonly [boolean, Busy] => {
          const queued = new Map(b.queued)
          const taken = queued.get(id) ?? force
          queued.delete(id)
          return [taken, { ...b, queued, writing: b.writing + 1 }]
        })
        yield* generate(id, f).pipe(
          Effect.catchCause((cause) => Effect.logWarning(`task ${id}: writing its stack's title failed`, cause)),
          Effect.ensuring(updateBusy((b) => ({ ...b, writing: b.writing - 1 }))),
        )
      })
      yield* FiberSet.run(writers, one.withPermits(1)(work))
    })

    const schedule = (id: TaskId, force = false): Effect.Effect<void> =>
      Effect.gen(function* () {
        const due = (yield* Clock.currentTimeMillis) + STACK_DEBOUNCE_MS
        yield* updateBusy((b) => ({ ...b, timers: new Set([...b.timers, id]) }))
        yield* FiberMap.run(
          timers,
          id,
          Effect.gen(function* () {
            const left = due - (yield* Clock.currentTimeMillis)
            if (left > 0) yield* Effect.sleep(left)
            yield* enqueue(id, force)
            yield* updateBusy((b) => ({ ...b, timers: new Set([...b.timers].filter((x) => x !== id)) }))
          }),
        )
      })

    const changed = Effect.fn("StackTitles.changed")(function* ({ before, after }: TaskChanged) {
      if (after === null) {
        if (before === null || before.kind !== "task") return
        const dropped = { fields: holds(before, null) ? fieldsOf(before, null) : null }
        const rows = yield* rowsOf(before)
        const belowId = stackedBelow(rows, before)?.id ?? null
        const below = belowId === null ? null : yield* repo.get(belowId)
        const under = below === null ? null : yield* settle(below, dropped)
        if (under !== null) yield* schedule(under.id)
        for (const level of stackedOn(rows, before.id).filter((x) => stackedBelow(rows, x)?.id === before.id)) {
          const bottom = yield* settle(level)
          if (bottom !== null) yield* schedule((yield* handOn(bottom, dropped)).id)
        }
        return
      }
      if (after.kind !== "task" || (before !== null && !watched(before, after))) return
      const dropped = { fields: null as Fields | null }
      const rows = yield* rowsOf(after)
      const wasId = before === null ? null : stackedBelow(rows, before)?.id
      if (wasId !== undefined && wasId !== null && wasId !== stackedBelow(rows, after)?.id) {
        const was = yield* repo.get(wasId)
        const bottom = was === null ? null : yield* settle(was, dropped)
        if (bottom !== null) yield* schedule(bottom.id)
      }
      const now = yield* repo.get(after.id)
      const bottom = now === null ? null : yield* settle(now)
      if (bottom !== null) yield* schedule((yield* handOn(bottom, dropped)).id)
    })

    const update = Effect.fn("StackTitles.update")(function* (id: TaskId, edit: StackEdit) {
      const t = yield* repo.get(id)
      if (t === null) return yield* new TaskNotFound({ id })
      const regenerate = edit.regenerate === true
      const edits = edit.title !== undefined || edit.description !== undefined
      if (regenerate && edits) return yield* new StackInvalid({ field: "regenerate", reason: "give a title or description, or regenerate, not both" })
      if (!regenerate && !edits) return yield* new StackInvalid({ field: "title", reason: "give a title, a description or regenerate: true" })
      if (edit.title !== undefined && chars(edit.title.trim()) > 200)
        return yield* new StackInvalid({ field: "title", reason: "title: at most 200 characters" })
      if (edit.description !== undefined && chars(edit.description.trim()) > 2000)
        return yield* new StackInvalid({ field: "description", reason: "description: at most 2000 characters" })
      const bottom = yield* settle(t)
      if (bottom === null)
        return yield* new StackInvalid({ field: "id", reason: "the task isn't in a stack: nothing lands after it, and it lands after nothing" })
      const updated = yield* tasks.change(
        bottom.id,
        () =>
          regenerate
            ? { stack_pinned: false }
            : {
                stack_pinned: true,
                ...(edit.title === undefined ? {} : { stack_title: blank(edit.title) }),
                ...(edit.description === undefined ? {} : { stack_description: blank(edit.description) }),
              },
        Actor.user,
      )
      if (regenerate) {
        yield* inputs.setInput(bottom.id, null)
        yield* enqueue(bottom.id, true)
      }
      return updated
    })

    const resume = FiberSet.run(
      writers,
      Effect.gen(function* () {
        yield* Effect.sleep(STACK_RESUME)
        const bottoms = new Set<TaskId>()
        for (const id of yield* inputs.openLevels) {
          const t = yield* repo.get(id)
          const st = t === null ? null : stackOf(yield* rowsOf(t), t)
          if (st !== null && !bottoms.has(st.bottom.id)) {
            bottoms.add(st.bottom.id)
            yield* enqueue(st.bottom.id, false)
          }
        }
      }).pipe(Effect.catchCause((cause) => Effect.logWarning("writing stacks' titles", cause))),
    ).pipe(Effect.asVoid, Effect.withSpan("StackTitles.resume"))

    const settled = SubscriptionRef.changes(busy).pipe(
      Stream.filter((b) => b.timers.size === 0 && b.queued.size === 0 && b.writing === 0),
      Stream.take(1),
      Stream.runDrain,
    )

    return { changed, update, resume, settled }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
