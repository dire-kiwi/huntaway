import { Effect, Option } from "effect"
import { ProjectId } from "@huntaway/contracts"
import type { Profile, Project, Task } from "@huntaway/contracts"
import { asciiLower } from "@huntaway/shared"
import { Identity } from "../platform/Identity.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { TaskRefs } from "../tasks/TaskRefs.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { ToolError } from "./tool.ts"
import type { McpCaller } from "./tool.ts"

export const grants = (p: Pick<Profile, "name" | "agent_access">, name: string): boolean =>
  p.name === name || p.agent_access.some((n) => n === "*" || n === name)

const sameText = (a: string, b: string) => asciiLower(a) === asciiLower(b)
const isOwn = (caller: McpCaller, board: Profile) => board.id === caller.profile.id

const pickOne = <A>(caller: McpCaller, what: string, found: ReadonlyArray<readonly [Profile, A]>, qualified: (b: Profile) => string) => {
  const own = found.find(([b]) => isOwn(caller, b))
  if (own !== undefined) return Effect.succeed(own[1])
  const [one, ...more] = found
  if (one === undefined) return Effect.fail(ToolError.notFound(what))
  return more.length === 0
    ? Effect.succeed(one[1])
    : Effect.fail(ToolError.other(`${what} is on more than one profile's board: name one of ${found.map(([b]) => qualified(b)).join(", ")} (or pass profile)`))
}

export interface Reach {
  readonly boards: (caller: McpCaller) => Effect.Effect<ReadonlyArray<Profile>>
  readonly pickBoards: (caller: McpCaller, profile: string | null) => Effect.Effect<ReadonlyArray<Profile>, ToolError>
  readonly ownBoards: (caller: McpCaller, profile: string | null) => Effect.Effect<ReadonlyArray<Profile>, ToolError>
  readonly project: (caller: McpCaller, ref: string, profile: string | null) => Effect.Effect<Project, ToolError>
  readonly task: (caller: McpCaller, ref: string, profile: string | null) => Effect.Effect<Task, ToolError>
  readonly projectOrOwn: (caller: McpCaller, ref: string | null, profile: string | null) => Effect.Effect<Project, ToolError>
  readonly profile: (id: Profile["id"]) => Effect.Effect<Profile | null>
  readonly hostName: string
}

export const makeReach = Effect.gen(function* () {
  const profiles = yield* ProfileRepo
  const projects = yield* ProjectRepo
  const refs = yield* TaskRefs
  const tasks = yield* TaskRepo
  const { hostName } = yield* Identity

  const boards = (caller: McpCaller) =>
    Effect.map(profiles.list, (all) => {
      const usable = all.filter((p) => isOwn(caller, p) || grants(p, caller.profile.name))
      return [...usable.filter((p) => isOwn(caller, p)), ...usable.filter((p) => !isOwn(caller, p))]
    })

  const pickBoards = Effect.fnUntraced(function* (caller: McpCaller, profile: string | null) {
    const all = yield* boards(caller)
    if (profile === null || profile === "all") return all
    const named = (p: Profile) => sameText(p.name, profile) || p.id === profile
    const found = all.find(named)
    if (found !== undefined) return [found]
    return yield* ToolError.notFound(
      (yield* profiles.list).some(named)
        ? `profile ${profile}'s board on ${hostName} doesn't let agents in profile ${caller.profile.name} use it. Ask the user: they can allow it in Settings → Profiles (edit ${profile}, "Agents from other profiles")`
        : `profile ${profile}`,
    )
  })

  const ownBoards = Effect.fnUntraced(function* (caller: McpCaller, profile: string | null) {
    const all = yield* pickBoards(caller, profile)
    return profile === null && all.some((b) => isOwn(caller, b)) ? all.filter((b) => isOwn(caller, b)) : all
  })

  const splitRef = Effect.fnUntraced(function* (ref: string) {
    const colon = ref.indexOf(":")
    if (colon <= 0) return [null, ref] as const
    const prefix = ref.slice(0, colon)
    return prefix === "all" || (yield* profiles.list).some((p) => sameText(p.name, prefix) || p.id === prefix)
      ? ([prefix, ref.slice(colon + 1)] as const)
      : ([null, ref] as const)
  })

  const project = Effect.fnUntraced(function* (caller: McpCaller, ref: string, profile: string | null) {
    if (ref.includes(":")) {
      const picked = yield* Effect.option(pickBoards(caller, profile))
      if (Option.isSome(picked)) {
        const found: Array<readonly [Profile, Project]> = []
        for (const b of picked.value) {
          const named = (yield* projects.list(b.id)).find((p) => sameText(p.name, ref))
          if (named !== undefined) found.push([b, named])
        }
        if (found.length > 0) return yield* pickOne(caller, `project ${ref}`, found, (b) => `${b.name}:${ref}`)
      }
    }
    const [prefix, key] = yield* splitRef(ref)
    const bs = yield* pickBoards(caller, prefix ?? profile)
    const byId = yield* projects.get(ProjectId.make(key))
    if (Option.isSome(byId) && bs.some((b) => b.id === byId.value.profile_id)) return byId.value
    const found: Array<readonly [Profile, Project]> = []
    for (const b of bs) {
      const list = yield* projects.list(b.id)
      const p = list.find((x) => sameText(x.key, key) || sameText(x.name, key)) ?? list.find((x) => x.former_keys.some((f) => sameText(f, key)))
      if (p !== undefined) found.push([b, p])
    }
    return yield* pickOne(caller, `project ${ref}`, found, (b) => `${b.name}:${key}`)
  })

  const task = Effect.fnUntraced(function* (caller: McpCaller, ref: string, profile: string | null) {
    const [prefix, rest] = yield* splitRef(ref)
    const bs = yield* pickBoards(caller, prefix ?? profile)
    return yield* refs.resolve(rest, { own: caller.profile.id ?? undefined, profiles: bs.map((b) => b.id) }).pipe(
      Effect.catchTags({
        TaskNotFound: () => Effect.fail(ToolError.notFound(`task ${ref}`)),
        TaskRefAmbiguous: (e) =>
          Effect.gen(function* () {
            if (e.candidates.every((c) => c.includes(":")))
              return yield* ToolError.other(`task ${ref} is on more than one profile's board: name one of ${e.candidates.join(", ")} (or pass profile)`)
            const named: Array<string> = []
            for (const id of e.candidates) {
              const t = yield* tasks.get(id)
              const p = t?.project_id == null ? Option.none<Project>() : yield* projects.get(t.project_id)
              named.push(`${t?.title ?? "?"} (id ${id}, in ${Option.match(p, { onNone: () => "?", onSome: (x) => x.name })})`)
            }
            return yield* ToolError.other(`task ${ref} could be more than one task: ${named.join(", ")}; name it by its id`)
          }),
      }),
    )
  })

  const projectOrOwn = Effect.fnUntraced(function* (caller: McpCaller, ref: string | null, profile: string | null) {
    if (ref !== null) return yield* project(caller, ref, profile)
    const own = profile === null ? (caller.task?.project_id ?? null) : null
    if (own === null) return yield* ToolError.other("project_id is required (use list_projects)")
    const found = yield* projects.get(own)
    return Option.isNone(found) ? yield* ToolError.notFound(`project ${own}`) : found.value
  })

  return {
    boards,
    pickBoards,
    ownBoards,
    project,
    task,
    projectOrOwn,
    profile: (id) => Effect.map(profiles.get(id), Option.getOrNull),
    hostName,
  } satisfies Reach
})
