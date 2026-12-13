import { Context, Effect, FileSystem, Layer, Option, Ref, Schema } from "effect"
import { TaskId } from "@huntaway/contracts"
import type { ProfileId, Task } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Identity } from "../platform/Identity.ts"
import { rowsOf } from "../platform/columns.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"

export class RoutineHostError extends Schema.TaggedError<RoutineHostError, { readonly brand: unique symbol }>()("RoutineHostError", {
  reason: Schema.String,
}) {}

export interface AssistantAccess {
  readonly assistant: (profile: ProfileId) => Effect.Effect<Task, RoutineHostError>
  readonly workspace: (assistant: Task) => Effect.Effect<string, RoutineHostError>
  readonly google: (profile: ProfileId) => Effect.Effect<string | null>
}

const idRows = rowsOf(Schema.Struct({ id: TaskId }))
const nameRows = rowsOf(Schema.Struct({ name: Schema.String }))

export type RoutineHostShape = Context.Service.Shape<typeof RoutineHost>

export class RoutineHost extends Context.Service<RoutineHost>()("huntaway-server/automations/RoutineHost", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const tasks = yield* TaskRepo
    const profiles = yield* ProfileRepo
    const identity = yield* Identity
    const fs = yield* FileSystem.FileSystem

    const access = yield* Ref.make<AssistantAccess>({
      assistant: Effect.fnUntraced(function* (profile: ProfileId) {
        const found = yield* idRows(sql`SELECT id FROM tasks WHERE profile_id = ${profile} AND task_type = 'assistant' LIMIT 1`)
        const t = found[0] === undefined ? null : yield* tasks.get(found[0].id)
        return t !== null ? t : yield* new RoutineHostError({ reason: "the profile has no assistant on this host yet" })
      }),
      workspace: Effect.fnUntraced(function* (assistant: Task) {
        const dir = assistant.work_dir
        if (dir === null) return yield* new RoutineHostError({ reason: "the assistant's workspace: it has none" })
        if (Option.isSome(yield* fs.readLink(dir).pipe(Effect.option))) {
          return yield* new RoutineHostError({ reason: `the assistant's workspace: ${dir} is a symlink` })
        }
        const isDir = yield* fs.stat(dir).pipe(
          Effect.map((s) => s.type === "Directory"),
          Effect.orElseSucceed(() => false),
        )
        return isDir ? dir : yield* new RoutineHostError({ reason: `the assistant's workspace: ${dir} isn't a folder` })
      }),
      google: () => Effect.succeed(null),
    })

    const elsewhere = Effect.fnUntraced(function* (profile: ProfileId) {
      const p = yield* profiles.get(profile)
      if (Option.isNone(p)) return null
      const host = p.value.assistant_host
      if (host === null || String(host) === String(identity.hostId)) return null
      const name = (yield* nameRows(sql`SELECT name FROM links WHERE id = ${host}`))[0]?.name ?? host
      return `${p.value.name}'s assistant runs on ${name}, so routines on ${identity.hostName} don't wake it: make this one on ${name}, in its assistant's Routines tab there`
    })

    return {
      register: (a: AssistantAccess) => Ref.set(access, a),
      assistant: (profile: ProfileId) => Effect.flatMap(Ref.get(access), (a) => a.assistant(profile)),
      workspace: (t: Task) => Effect.flatMap(Ref.get(access), (a) => a.workspace(t)),
      google: (profile: ProfileId) => Effect.flatMap(Ref.get(access), (a) => a.google(profile)),
      elsewhere,
    }
  }),
}) {
  static readonly layer = Layer.effect(RoutineHost, RoutineHost.make)
}
