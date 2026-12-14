import { Effect, Predicate, Result, Schema } from "effect"
import { Invalid } from "@huntaway/contracts"
import type { Project } from "@huntaway/contracts"
import { Identity } from "../platform/Identity.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Permissions } from "./Permissions.ts"
import type { Asker } from "./Permissions.ts"
import type { PromptKind } from "./prompts.ts"

export const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)

export const field = (v: unknown, ...path: ReadonlyArray<string>): unknown => path.reduce<unknown>((x, k) => (isRecord(x) ? x[k] : undefined), v)

export const textOf = (v: unknown, fallback: string, ...path: ReadonlyArray<string>): string => {
  const s = field(v, ...path)
  return typeof s === "string" ? s : fallback
}

export const unreadableApproval = new Invalid({ field: "input", reason: "the approved change doesn't read: call it again" })

export const readApproved = <S extends Schema.Top & { readonly DecodingServices: never }>(schema: S, input: unknown) =>
  Effect.fromOption(Schema.decodeUnknownOption(schema)(input)).pipe(Effect.mapError(() => unreadableApproval))

export const isSafeMutation = (keys: ReadonlyArray<string>, enabled: boolean, wasEnabled: boolean) =>
  keys.every((k) => k === "name" || k === "enabled") && (!enabled || wasEnabled)

export const deletedMeanwhileMessage = (kind: "workflow" | "automation", name: string) => `the ${kind} "${name}" was deleted meanwhile, so nothing was changed`

export const makeApprovalContext = Effect.gen(function* () {
  const permissions = yield* Permissions
  const taskRepo = yield* TaskRepo
  const { hostName } = yield* Identity

  const projectRef = (p: Pick<Project, "id" | "key" | "name">) => ({ id: p.id, key: p.key, name: p.name, host: hostName })

  const askedBy = Effect.fnUntraced(function* (asker: Asker | null, omitNullKey = false) {
    if (asker === null) return null
    const t = yield* taskRepo.get(asker.run.task_id)
    if (t === null) return null
    return omitNullKey && t.kind !== "task" ? { id: t.id, title: t.title } : { id: t.id, key: t.kind === "task" ? t.key : null, title: t.title }
  })

  const saved = (asker: Asker | null) => (asker === null ? Effect.succeedNone : permissions.asked(asker.call_id))

  const ask = <E>(opts: {
    readonly asker: Asker
    readonly kind: Exclude<PromptKind, "tool">
    readonly tool: string
    readonly input: unknown
    readonly what: string
    readonly nothing: string
    readonly onDeny: (message: string) => E
  }): Effect.Effect<unknown, E> =>
    Effect.flatMap(permissions.approve(opts.asker, opts.kind, opts.tool, opts.input), (answer) =>
      Result.isSuccess(answer)
        ? Effect.succeed(answer.success)
        : Effect.fail(opts.onDeny(`The user didn't approve ${opts.what}, so nothing was ${opts.nothing}: ${answer.failure}`)),
    )

  return { permissions, taskRepo, hostName, projectRef, askedBy, saved, ask }
})
