import { Context, Effect, Layer, Option, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Conflict, Invalid, NotFound, TaskId, Unavailable } from "@huntaway/contracts"
import type {
  MemoryCommit,
  MemoryDiff,
  MemoryFileContent,
  MemoryOverview,
  MemoryWrite,
  Profile,
  ProfileId,
  Project,
  ProjectId,
  Task,
} from "@huntaway/contracts"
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
import type { SendRefused } from "../runs/Runs.ts"
import { reachesAgent } from "../runs/queue.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import type { TaskNotFound } from "../tasks/Tasks.ts"
import { formatNumber } from "../prompts/memory.ts"
import { importMessage, MAX_IMPORT } from "./memory/text.ts"
import { Memory } from "./Memory.ts"

// Each profile's assistant (docs/plan/06-server.md, Assistant; inventory 02, section 2.12; huntaway's
// agent/assistant.ts): one long-lived thread in no project, keyed `A-<n>`, that the user talks to from the sidebar. It
// is a task (`task_type` "assistant"), so it has the thread, runs, steering, compaction, prompts and board tools of any
// other, but it works in a workspace of its own (`assistants/<task id>` in the data folder, `Memory`) and never goes to
// review or merge (`tasks/decide.ts` refuses those statuses). It is made the first time it's asked for (`get`), in one
// transaction that looks for it first, so two first opens make one; it goes only with its profile.
//
// A profile can name another host for its assistant (`assistant_host`). Then `get` and `send` are refused here unless
// asked for this host's own (`here`): the hub sends them to that host (`hosts/AssistantHost.ts`, 7.4), asking for its
// own there, and a board that found the assistant's host asks it so. Its memory, Google and brief are refused here
// unless this host has the assistant (`here`), as the old server refused them.
//
// HE-163: each project can have an assistant of its own, the same kind of thread made the same way, for the project
// `assistant_project_id` names (it stays in no project, off the boards, keyed `A-<n>` with the profile's). Every method
// takes its owner: the profile (its own assistant, as before), or one of the profile's projects. A project's assistant
// is on the project's host, so it never goes to the profile's assistant host; it goes with its project.

/** The assistant's folder, relative to the data folder (so it moves with it). */
export const workDirOf = (task: TaskId): string => `assistants/${task}`

/** Whose assistant: the profile's own, or (HE-163) one of its projects'. */
export type Owner = ProfileId | { readonly profile: ProfileId; readonly project: ProjectId }

/** The owner a call names: its profile's assistant, or its project's when it names one. */
export const ownerOf = (profile: ProfileId, project: ProjectId | null | undefined): Owner =>
  project === null || project === undefined ? profile : { profile, project }

const profileOfOwner = (o: Owner): ProfileId => (typeof o === "string" ? o : o.profile)
const projectOfOwner = (o: Owner): ProjectId | null => (typeof o === "string" ? null : o.project)

const IdRow = Schema.Struct({ id: TaskId })
const idRows = rowsOf(IdRow)

/** The profile's assistant and its workspace, ready. */
export interface Opened {
  readonly task: Task
  readonly dir: string
}

type Errors = NotFound | Invalid | Conflict | Unavailable

export interface AssistantShape {
  /**
   * The profile's assistant, made the first time it's asked for (with its workspace and memory files). `Unavailable`
   * when the profile's assistant runs on another host and this one has none, unless `here` (this host's own, whatever
   * the profile says: the old `?local=1`).
   */
  readonly get: (owner: Owner, here?: boolean) => Effect.Effect<Task, NotFound | Invalid | Unavailable>
  /** The profile's (or project's) assistant, if it has one (none is made). */
  readonly find: (owner: Owner) => Effect.Effect<Task | null>
  /** Sends the user's message to the assistant (starting its agent or steering it); a message settles its open questions. */
  readonly send: (owner: Owner, text: string, here?: boolean) => Effect.Effect<Task, NotFound | Invalid | Unavailable | TaskNotFound | SendRefused>
  /**
   * The assistant and its workspace, made ready (checked, seeded, with history). `Conflict` when the profile's assistant
   * runs on another host and this one has none (its memory is there).
   */
  readonly open: (owner: Owner) => Effect.Effect<Opened, NotFound | Invalid | Conflict | Unavailable>
  /** The profile's assistant is on this host: `Conflict` when it runs on another (and this one has none), as `open`. */
  readonly here: (profile: ProfileId) => Effect.Effect<void, NotFound | Conflict>
  readonly memory: (owner: Owner) => Effect.Effect<MemoryOverview, Errors>
  readonly memoryFile: (owner: Owner, path: string, rev: string | null) => Effect.Effect<MemoryFileContent, Errors>
  readonly writeMemoryFile: (owner: Owner, path: string, content: string, expected: string | null, force: boolean) => Effect.Effect<MemoryWrite, Errors>
  readonly memoryHistory: (owner: Owner, path: string | null) => Effect.Effect<{ readonly commits: ReadonlyArray<MemoryCommit> }, Errors>
  readonly memoryDiff: (owner: Owner, rev: string, path: string | null) => Effect.Effect<MemoryDiff, Errors>
  readonly restoreMemory: (owner: Owner, path: string, rev: string) => Effect.Effect<MemoryWrite, Errors>
  /** Sends another assistant's answer to the import prompt to the assistant, as data, to fold into its memory. */
  readonly importMemory: (owner: Owner, text: string) => Effect.Effect<Task, Errors | TaskNotFound | SendRefused>
  /**
   * The assistant whose workspace a run of `task` works in: the assistant itself, and a routine thread's assistant (its
   * parent, in the same folder). None for other threads; `Unavailable` for a routine whose assistant or workspace is gone.
   */
  readonly whoseWorkspace: (task: Task) => Effect.Effect<Task | null, Unavailable>
}

export class Assistant extends Context.Service<Assistant, AssistantShape>()("huntaway-server/assistant/Assistant") {
  static readonly layer = Layer.effect(
    Assistant,
    Effect.gen(function* () {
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
        if (Option.isNone(p)) return yield* new NotFound({ what: "profile", id: profile })
        return p.value
      })

      /** The profile's project `id` (HE-163), not archived: what its assistant is for. */
      const projectOf = Effect.fnUntraced(function* (profile: ProfileId, id: ProjectId) {
        const found = yield* projects.get(id)
        if (Option.isNone(found) || found.value.profile_id !== profile) return yield* new NotFound({ what: "project", id })
        if (found.value.archived_at !== null) return yield* new Invalid({ field: "project_id", reason: `${found.value.name} is archived` })
        return found.value
      })

      /** Another host this profile's assistant runs on, if it names one. */
      const hostElsewhere = (p: Profile) =>
        p.assistant_host !== null && String(p.assistant_host) !== String(identity.hostId) ? String(p.assistant_host) : null

      /** Made in one transaction that looks for it first, so two first opens make one. */
      const make = Effect.fnUntraced(function* (p: Profile, project: Project | null) {
        const id = TaskId.make(yield* random.uuidV4().pipe(Effect.orDie))
        const at = yield* nowTimestamp
        const configs = yield* tasks.configs(p.id, null)
        const config = configs.find((c) => c === p.assistant_config_id) ?? configs[0] ?? null
        // HE-162: on the agent that config runs, with the model and effort the profile picks for its assistant.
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
                  // Its title stays: it isn't renamed after the user's prompts.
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
          // Its host's (the hub asks it there, `hosts/AssistantHost.ts`), unless this host's own is asked for; a project's is
          // on the project's host, this one.
          const elsewhere = local || project !== null ? null : hostElsewhere(p)
          if (elsewhere !== null) return yield* new Unavailable({ what: "assistant host", reason: `${p.name}'s assistant runs on another host (${elsewhere})` })
          task = yield* make(p, project)
        }
        // Its workspace with its memory files, made again if it went missing (its history comes with its first run).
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
        // The user's reply answers the questions it asked, and skips its permission prompts, so that it reads the reply now;
        // a board command it never sees (HE-102: `/output-style`) doesn't.
        if (reachesAgent(text)) {
          yield* questions.settle(after.id, "replied")
          yield* permissions.skipFor(after.id)
        }
        return after
      })

      const here = Effect.fn("Assistant.here")(function* (owner: Owner) {
        const p = yield* profileOf(profileOfOwner(owner))
        // One this host has is its own, whatever its profile says now; a project's is always this host's.
        const there = yield* find(owner)
        const elsewhere = typeof owner === "string" ? hostElsewhere(p) : null
        if (there === null && elsewhere !== null) {
          return yield* new Conflict({ reason: "in_use", detail: `${p.name}'s assistant runs on another host (${elsewhere}): its memory is there` })
        }
        return there
      })

      const open = Effect.fn("Assistant.open")(function* (owner: Owner) {
        const there = yield* here(owner)
        const task = there ?? (yield* get(owner))
        const dir = yield* memory.checked(task)
        yield* memory.ensure(dir)
        return { task, dir }
      })

      const importMemory = Effect.fn("Assistant.importMemory")(function* (owner: Owner, text: string) {
        if (text.trim() === "") return yield* new Invalid({ field: "text", reason: "paste what the other assistant answered" })
        if (new TextEncoder().encode(text).length > MAX_IMPORT) {
          return yield* new Invalid({ field: "text", reason: `that's more than ${formatNumber(MAX_IMPORT)} characters: paste the most useful part` })
        }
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

      return Assistant.of({
        get: (owner, local) => get(owner, local),
        find,
        send: (owner, text, local) => send(owner, text, local),
        open,
        here: (profile) => Effect.asVoid(here(profile)),
        memory: (owner) => opened(owner, ({ task, dir }) => memory.overview(task.id, dir)),
        memoryFile: (owner, path, rev) => opened(owner, ({ dir }) => memory.read(dir, path, rev)),
        writeMemoryFile: (owner, path, content, expected, force) => opened(owner, ({ dir }) => memory.write(dir, path, content, expected, force)),
        memoryHistory: (owner, path) => opened(owner, ({ dir }) => Effect.map(memory.history(dir, path), (commits) => ({ commits }))),
        memoryDiff: (owner, rev, path) => opened(owner, ({ dir }) => memory.diff(dir, rev, path)),
        restoreMemory: (owner, path, rev) => opened(owner, ({ dir }) => memory.restore(dir, path, rev)),
        importMemory,
        whoseWorkspace,
      })
    }),
  )
}
