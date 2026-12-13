import { Context, Effect, Layer, Option, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Conflict, Invalid, NotFound, TaskId, Unavailable } from "@huntaway/contracts"
import type { Profile, ProfileId, Project, ProjectId, Task } from "@huntaway/contracts"
import { Permissions } from "../permissions/Permissions.ts"
import { Questions } from "../permissions/Questions.ts"
import { nowTimestamp, rowsOf } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { Identity } from "../platform/Identity.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { agentOf, assistantStart } from "../profiles/assistantStart.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { Runs } from "../runs/Runs.ts"
import { reachesAgent } from "../runs/queue.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { formatNumber } from "../prompts/memory.ts"
import { importMessage, MAX_IMPORT } from "./memory/text.ts"
import { Memory } from "./Memory.ts"

export const workDirOf = (task: TaskId): string => `assistants/${task}`
export type Owner = ProfileId | { readonly profile: ProfileId; readonly project: ProjectId }
export const ownerOf = (profile: ProfileId, project: ProjectId | null | undefined): Owner =>
  project === null || project === undefined ? profile : { profile, project }

const profileOfOwner = (o: Owner): ProfileId => (typeof o === "string" ? o : o.profile)
const projectOfOwner = (o: Owner): ProjectId | null => (typeof o === "string" ? null : o.project)
const idRows = rowsOf(Schema.Struct({ id: TaskId }))
const utf8 = new TextEncoder()

export interface Opened {
  readonly task: Task
  readonly dir: string
}

export class Assistant extends Context.Service<Assistant>()("huntaway-server/assistant/Assistant", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const tasks = yield* TaskRepo
    const profiles = yield* ProfileRepo
    const agentConfigs = yield* AgentConfigRepo
    const projects = yield* ProjectRepo
    const identity = yield* Identity
    const events = yield* Events
    const runs = yield* Runs
    const questions = yield* Questions
    const permissions = yield* Permissions
    const memory = yield* Memory
    const random = yield* SecureRandom.SecureRandom

    const find = Effect.fn("Assistant.find")(function* (owner: Owner) {
      const found = yield* idRows(
        db.sql`SELECT id FROM tasks WHERE profile_id = ${profileOfOwner(owner)} AND kind = 'task' AND task_type = 'assistant'
          AND assistant_project_id IS ${projectOfOwner(owner)} ORDER BY rowid LIMIT 1`,
      )
      return found[0] === undefined ? null : yield* tasks.get(found[0].id)
    })

    const profileOf = Effect.fnUntraced(function* (profile: ProfileId) {
      const p = yield* profiles.get(profile)
      return Option.isSome(p) ? p.value : yield* new NotFound({ what: "profile", id: profile })
    })

    const projectOf = Effect.fnUntraced(function* (profile: ProfileId, id: ProjectId) {
      const found = yield* projects.get(id)
      if (Option.isNone(found) || found.value.profile_id !== profile) return yield* new NotFound({ what: "project", id })
      if (found.value.archived_at !== null) return yield* new Invalid({ field: "project_id", reason: `${found.value.name} is archived` })
      return found.value
    })

    const hostElsewhere = (p: Profile) => (p.assistant_host !== null && String(p.assistant_host) !== String(identity.hostId) ? String(p.assistant_host) : null)

    const make = Effect.fnUntraced(function* (p: Profile, project: Project | null) {
      const id = TaskId.make(yield* random.uuidV4().pipe(Effect.orDie))
      const at = yield* nowTimestamp
      const configs = yield* tasks.configs(p.id, null)
      const config = configs.find((c) => c === p.assistant_config_id) ?? configs[0] ?? null
      const cfg = config === null ? null : Option.getOrNull(yield* agentConfigs.get(config))
      const start = assistantStart({ profile: p, agent: agentOf(cfg), was: null })
      const made = yield* db.tx(
        Effect.gen(function* () {
          const there = yield* find(ownerOf(p.id, project?.id))
          if (there !== null) return { task: there, made: false }
          yield* tasks.insert(
            id,
            {
              family: "assistant",
              profile_id: p.id,
              project_id: null,
              generateTitle: false,
              columns: {
                title: project === null ? "Assistant" : `${project.name} assistant`,
                description: "",
                status: "todo",
                use_worktree: false,
                task_type: "assistant",
                work_dir: workDirOf(id),
                title_pinned: true,
                claude_config_id: config,
                model: start.model,
                effort: start.effort,
                assistant_project_id: project?.id ?? null,
              },
            },
            at,
          )
          const task = yield* tasks.get(id)
          if (task === null) return yield* Effect.die(new Error("the assistant's row is gone"))
          return { task, made: true }
        }),
      )
      if (made.made) yield* events.emit({ type: "task", task: made.task })
      return made.task
    })

    const get = Effect.fn("Assistant.get")(function* (owner: Owner, local = false) {
      const p = yield* profileOf(profileOfOwner(owner))
      const forProject = projectOfOwner(owner)
      const project = forProject === null ? null : yield* projectOf(p.id, forProject)
      let task = yield* find(owner)
      if (task === null) {
        const elsewhere = local || project !== null ? null : hostElsewhere(p)
        if (elsewhere !== null) return yield* new Unavailable({ what: "assistant host", reason: `${p.name}'s assistant runs on another host (${elsewhere})` })
        task = yield* make(p, project)
      }
      const made = task
      yield* memory.checked(made).pipe(
        Effect.flatMap((dir) => memory.ensure(dir)),
        Effect.catch((e) => Effect.logWarning(`task=${made.id} the assistant's folder: ${e.reason}`)),
      )
      return task
    })

    const send = Effect.fn("Assistant.send")(function* (owner: Owner, text: string, local = false) {
      const task = yield* get(owner, local)
      const after = yield* runs.send(task.id, { text, source: "user" })
      if (reachesAgent(text)) {
        yield* questions.settle(after.id, "replied")
        yield* permissions.skipFor(after.id)
      }
      return after
    })

    const here = Effect.fn("Assistant.here")(function* (owner: Owner) {
      const p = yield* profileOf(profileOfOwner(owner))
      const there = yield* find(owner)
      const elsewhere = typeof owner === "string" ? hostElsewhere(p) : null
      if (there === null && elsewhere !== null)
        return yield* new Conflict({ reason: "in_use", detail: `${p.name}'s assistant runs on another host (${elsewhere}): its memory is there` })
      return there
    })

    const open = Effect.fn("Assistant.open")(function* (owner: Owner): Effect.fn.Return<Opened, NotFound | Invalid | Conflict | Unavailable> {
      const task = (yield* here(owner)) ?? (yield* get(owner))
      const dir = yield* memory.checked(task)
      yield* memory.ensure(dir)
      return { task, dir }
    })

    const importMemory = Effect.fn("Assistant.importMemory")(function* (owner: Owner, text: string) {
      if (text.trim() === "") return yield* new Invalid({ field: "text", reason: "paste what the other assistant answered" })
      if (utf8.encode(text).length > MAX_IMPORT)
        return yield* new Invalid({ field: "text", reason: `that's more than ${formatNumber(MAX_IMPORT)} characters: paste the most useful part` })
      yield* open(owner)
      return yield* send(owner, importMessage(text))
    })

    const whoseWorkspace = Effect.fn("Assistant.whoseWorkspace")(function* (task: Task) {
      if (task.kind !== "task") return null
      if (task.task_type === "assistant") return task
      if (task.task_type !== "routine") return null
      const parent = task.parent_id === null ? null : yield* tasks.get(task.parent_id)
      if (parent !== null && parent.kind === "task" && parent.task_type === "assistant" && parent.work_dir === task.work_dir) return parent
      return yield* new Unavailable({ what: "assistant workspace", reason: "this routine thread's assistant, or its workspace, is gone" })
    })

    const opened = <A, E>(owner: Owner, f: (o: Opened) => Effect.Effect<A, E>) => Effect.flatMap(open(owner), f)

    return {
      get: (owner: Owner, local?: boolean) => get(owner, local),
      find,
      send: (owner: Owner, text: string, local?: boolean) => send(owner, text, local),
      open,
      here: (profile: ProfileId) => Effect.asVoid(here(profile)),
      memory: (owner: Owner) => opened(owner, ({ task, dir }) => memory.overview(task.id, dir)),
      memoryFile: (owner: Owner, path: string, rev: string | null) => opened(owner, ({ dir }) => memory.read(dir, path, rev)),
      writeMemoryFile: (owner: Owner, path: string, content: string, expected: string | null, force: boolean) =>
        opened(owner, ({ dir }) => memory.write(dir, path, content, expected, force)),
      memoryHistory: (owner: Owner, path: string | null) => opened(owner, ({ dir }) => Effect.map(memory.history(dir, path), (commits) => ({ commits }))),
      memoryDiff: (owner: Owner, rev: string, path: string | null) => opened(owner, ({ dir }) => memory.diff(dir, rev, path)),
      restoreMemory: (owner: Owner, path: string, rev: string) => opened(owner, ({ dir }) => memory.restore(dir, path, rev)),
      importMemory,
      whoseWorkspace,
    }
  }),
}) {
  static readonly layer = Layer.effect(Assistant, Assistant.make)
}
