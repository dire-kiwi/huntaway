import { Context, Effect, Layer, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Conflict, PenId, TaskId } from "@huntaway/contracts"
import type { AgentConfigId, NewPen, PenPatch, ProfileId } from "@huntaway/contracts"
import { Changes } from "../platform/Changes.ts"
import type { Actor } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProfileNotFound } from "../profiles/Profiles.ts"
import { checkPenName, nextPenColor, reordered } from "./penChecks.ts"
import { PenRepo } from "./PenRepo.ts"
import { TaskRepo } from "./TaskRepo.ts"
import { Tasks } from "./Tasks.ts"

export class PenNotFound extends Schema.TaggedError<PenNotFound, { readonly brand: unique symbol }>()("PenNotFound", { id: Schema.String }) {}
const taken = (name: string) => new Conflict({ reason: "duplicate_name", detail: `there's a pen named ${name} already` })
export const penThreadTitle = (name: string): string => `Pen: ${name}`

export class Pens extends Context.Service<Pens>()("huntaway-server/tasks/Pens", {
  make: Effect.gen(function* () {
    const repo = yield* PenRepo
    const taskRepo = yield* TaskRepo
    const profiles = yield* ProfileRepo
    const tasks = yield* Tasks
    const db = yield* Db
    const events = yield* Events
    const changes = yield* Changes
    const random = yield* SecureRandom.SecureRandom

    const load = Effect.fnUntraced(function* (id: string) {
      const pen = yield* repo.get(id)
      if (pen === null) return yield* new PenNotFound({ id })
      return pen
    })
    const changed = (profile: ProfileId) => Effect.flatMap(repo.list(profile), (pens) => events.emit({ type: "pens", profile_id: profile, pens }))
    const threadConfig = Effect.fnUntraced(function* (profile: ProfileId, picked: AgentConfigId | null) {
      const configs = yield* taskRepo.configs(profile, null)
      return configs.find((c) => c === picked) ?? configs[0] ?? null
    })
    const insertThread = Effect.fnUntraced(function* (id: TaskId, profile: ProfileId, type: "pens" | "pen", title: string, config: AgentConfigId | null) {
      yield* taskRepo.insert(
        id,
        {
          family: "scratch",
          profile_id: profile,
          project_id: null,
          generateTitle: false,
          columns: { title, description: "", status: "todo", use_worktree: false, task_type: type, title_pinned: true, claude_config_id: config },
        },
        yield* nowTimestamp,
      )
      const task = yield* taskRepo.get(id)
      if (task === null) return yield* Effect.die(new Error("the thread's row is gone"))
      return task
    })
    const findPensThread = (profile: ProfileId) =>
      Effect.map(taskRepo.list({ _tag: "Projectless", profile_id: profile, include_pens: true }), (all) => all.find((t) => t.task_type === "pens") ?? null)

    return {
      list: Effect.fn("Pens.list")(function* (profile: ProfileId) {
        if ((yield* profiles.get(profile))._tag === "None") return yield* new ProfileNotFound({ id: profile })
        return yield* repo.list(profile)
      }),
      create: Effect.fn("Pens.create")(function* (input: NewPen) {
        const name = yield* Effect.fromResult(checkPenName(input.name))
        const id = PenId.make(yield* random.uuidV4())
        const now = yield* nowTimestamp
        return yield* db.tx(
          Effect.gen(function* () {
            if ((yield* profiles.get(input.profile_id))._tag === "None") return yield* new ProfileNotFound({ id: input.profile_id })
            if ((yield* repo.byName(input.profile_id, name)) !== null) return yield* taken(name)
            const color = input.color ?? nextPenColor((yield* repo.list(input.profile_id)).map((p) => p.color))
            yield* repo.insert({ id, profile_id: input.profile_id, name, active: input.active ?? true, color, now })
            yield* changed(input.profile_id)
            return yield* load(id).pipe(Effect.orDie)
          }),
        )
      }),
      update: Effect.fn("Pens.update")(function* (id: PenId, patch: PenPatch) {
        const name = patch.name === undefined ? undefined : yield* Effect.fromResult(checkPenName(patch.name))
        const now = yield* nowTimestamp
        const { before, after } = yield* db.tx(
          Effect.gen(function* () {
            const was = yield* load(id)
            if (name !== undefined) {
              const other = yield* repo.byName(was.profile_id, name)
              if (other !== null && other.id !== id) return yield* taken(name)
            }
            yield* repo.update(id, { name, active: patch.active, color: patch.color }, now)
            if (patch.index !== undefined) yield* repo.order(reordered(yield* repo.list(was.profile_id), id, patch.index).map((p) => p.id))
            yield* changed(was.profile_id)
            return { before: was, after: yield* load(id) }
          }),
        )
        if (after.thread_id !== null && after.name !== before.name) {
          const title = penThreadTitle(after.name)
          yield* tasks
            .change(after.thread_id, (t) => (t.title === title ? null : { title }), { _tag: "Board" })
            .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
        }
        return after
      }),
      delete: Effect.fn("Pens.delete")(function* (id: PenId, by: Actor) {
        const { pen, left } = yield* db.tx(
          Effect.gen(function* () {
            const gone = yield* load(id)
            if (by._tag === "Agent" && gone.thread_id !== null && by.task_id === gone.thread_id)
              return yield* new Conflict({ reason: "in_use", detail: "a pen's thread can't delete its pen: the user does that from the board" })
            const out = yield* taskRepo.getMany(yield* repo.delete(id))
            for (const task of out) yield* events.emit({ type: "task", task })
            yield* changed(gone.profile_id)
            return { pen: gone, left: out }
          }),
        )
        yield* Effect.forEach(left, (after) => changes.offer({ _tag: "TaskChanged", before: Object.assign({}, after, { pen_id: id }), after, cause: by }), {
          concurrency: 1,
          discard: true,
        })
        if (pen.thread_id !== null) {
          const thread = yield* taskRepo.get(pen.thread_id)
          if (thread !== null && thread.kind === "task" && thread.task_type === "pen")
            yield* tasks.delete(thread.id, { deleteBranch: false }, by).pipe(Effect.catchTags({ TaskNotFound: () => Effect.void, Conflict: () => Effect.void }))
        }
        return left.map((t) => t.id)
      }),
      thread: Effect.fn("Pens.thread")(function* (profile: ProfileId) {
        const had = yield* findPensThread(profile)
        if (had !== null) return had
        const p = yield* profiles.get(profile)
        if (p._tag === "None") return yield* new ProfileNotFound({ id: profile })
        const id = TaskId.make(yield* random.uuidV4())
        const config = yield* threadConfig(profile, p.value.threads_config_id)
        const made = yield* db.tx(
          Effect.gen(function* () {
            const there = yield* findPensThread(profile)
            return there !== null ? { task: there, made: false } : { task: yield* insertThread(id, profile, "pens", "Pens", config), made: true }
          }),
        )
        if (made.made) yield* events.emit({ type: "task", task: made.task })
        return made.task
      }),
      penThread: Effect.fn("Pens.penThread")(function* (penId: PenId) {
        const pen = yield* load(penId)
        if (pen.thread_id !== null) {
          const had = yield* taskRepo.get(pen.thread_id)
          if (had !== null) return had
        }
        const p = yield* profiles.get(pen.profile_id)
        const config = yield* threadConfig(pen.profile_id, p._tag === "Some" ? p.value.threads_config_id : null)
        const id = TaskId.make(yield* random.uuidV4())
        const now = yield* nowTimestamp
        return yield* db.tx(
          Effect.gen(function* () {
            const was = yield* load(penId)
            const there = was.thread_id === null ? null : yield* taskRepo.get(was.thread_id)
            if (there !== null) return there
            const task = yield* insertThread(id, was.profile_id, "pen", penThreadTitle(was.name), config)
            yield* repo.update(penId, { thread_id: id }, now)
            yield* events.emit({ type: "task", task })
            yield* changed(was.profile_id)
            return task
          }),
        )
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
