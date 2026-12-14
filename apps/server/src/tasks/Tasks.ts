import { Context, Effect, Layer, Option, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Conflict, Invalid, NotFound, PenId, TaskId } from "@huntaway/contracts"
import type { AgentConfigId, NewTask, ProjectId, Task, TaskFilter, TaskPatch, Timestamp } from "@huntaway/contracts"
import { isClaudeModel, isCodexAlias, isCodexModel } from "@huntaway/shared"
import { Changes } from "../platform/Changes.ts"
import type { Actor, ChangeNote } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { ProfileNotFound } from "../profiles/Profiles.ts"
import { ProjectNotFound } from "../projects/Projects.ts"
import { decideCreate, decideDeleted, decideUpdate, deriveColumns } from "./decide.ts"
import type { CreateFacts, NewRow, TaskColumns, UpdateFacts } from "./decide.ts"
import { MergeFacts, needsGitFacts } from "./MergeFacts.ts"
import type { GitFacts } from "./MergeFacts.ts"
import { canBeInPen, checkPenName, nextPenColor, penWanted } from "./penChecks.ts"
import { PenRepo } from "./PenRepo.ts"
import { RepoBranches } from "./RepoBranches.ts"
import { checkSet, closedUnmerged, freeBranchName, handOnSet, leadOf, setBranchBase, setPenName } from "./sets.ts"
import { TaskRepo } from "./TaskRepo.ts"
import type { ProjectRef } from "./TaskRepo.ts"

export class TaskNotFound extends Schema.TaggedError<TaskNotFound, { readonly brand: unique symbol }>()("TaskNotFound", { id: Schema.String }) {}

const namedBy = (fields: Pick<TaskPatch, "depends_on" | "merges_into" | "start_from">): ReadonlyArray<string> => [
  ...(fields.depends_on ?? []),
  ...(typeof fields.start_from === "object" && fields.start_from?.type === "task" ? [fields.start_from.task_id] : []),
  ...(typeof fields.merges_into === "string" && fields.merges_into.trim() !== "" ? [fields.merges_into.trim()] : []),
]

const newTaskPen = (task: Task, name: string | null | undefined): Effect.Effect<string | null, Invalid> => {
  if (name == null || name.trim() === "") return Effect.succeed(null)
  return canBeInPen(task)
    ? Effect.fromResult(checkPenName(name))
    : Effect.fail(new Invalid({ field: "pen", reason: "only a task on the board can be in a pen" }))
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase()

const hasCustomApi = (cfg: AgentConfigRow): boolean => cfg.agent === "claude" && cfg.api_url !== null && cfg.api_url.trim() !== ""

const modelCompatibleWith = (cfg: AgentConfigRow | null, model: string): boolean => {
  if (cfg === null) return !isCodexModel(model) && !isCodexAlias(model)
  if (cfg.agent === "claude") return isClaudeModel(model) || hasCustomApi(cfg)
  if (cfg.agent === "codex") return isCodexModel(model) || isCodexAlias(model)
  return false
}

const knownIncompatible = (cfg: AgentConfigRow | null, model: string): boolean => {
  if (cfg === null) return isCodexModel(model) || isCodexAlias(model)
  if (cfg.agent === "codex") return isClaudeModel(model)
  if (cfg.agent === "claude") return !hasCustomApi(cfg) && (isCodexModel(model) || isCodexAlias(model))
  return false
}

const followerInput = (
  input: NewTask,
  project: ProjectId,
  picked: { readonly claude_config_id: AgentConfigId | undefined; readonly model: string | null | undefined },
): NewTask => ({
  project_id: project,
  title: input.title,
  description: input.description,
  status: input.status === "in_progress" ? "todo" : input.status,
  resolution: input.resolution,
  use_worktree: input.use_worktree,
  model: picked.model,
  effort: input.effort,
  output_style: input.output_style,
  ...(picked.claude_config_id === undefined ? {} : { claude_config_id: picked.claude_config_id }),
  labels: input.labels,
  external_links: input.external_links,
})

const movedOn = (read: Task, now: Task) =>
  now.status !== read.status || now.merging !== read.merging || now.merges_into !== read.merges_into || now.branch !== read.branch || now.pr_url !== read.pr_url

interface Changed {
  readonly before: Task | null
  readonly after: Task | null
}

export class Tasks extends Context.Service<Tasks>()("huntaway-server/tasks/Tasks", {
  make: Effect.gen(function* () {
    const repo = yield* TaskRepo
    const agentConfigs = yield* AgentConfigRepo
    const db = yield* Db
    const events = yield* Events
    const changes = yield* Changes
    const locks = yield* KeyedLock
    const random = yield* SecureRandom.SecureRandom
    const pens = yield* PenRepo
    const mergeFacts = yield* MergeFacts
    const config = yield* ServerConfig
    const branches = yield* RepoBranches

    const load = Effect.fnUntraced(function* (id: string) {
      const task = yield* repo.get(id)
      if (task === null) return yield* new TaskNotFound({ id })
      return task
    })
    const offer = (cause: Actor, done: ReadonlyArray<Changed>, notes?: ReadonlyArray<ChangeNote>) =>
      Effect.forEach(done, ({ before, after }) => changes.offer({ _tag: "TaskChanged", before, after, cause, notes }), { concurrency: 1, discard: true })

    const linkable = Effect.fnUntraced(function* (projectId: Task["project_id"], named: ReadonlyArray<string>) {
      const own = projectId === null ? [] : yield* repo.projectTasks(projectId)
      return [...own, ...(yield* repo.getMany(named.filter((id) => !own.some((t) => t.id === id))))]
    })

    const updateFacts = Effect.fnUntraced(function* (before: Task, patch: TaskPatch, git: GitFacts): Effect.fn.Return<UpdateFacts> {
      const project: ProjectRef | null = before.project_id === null ? null : yield* repo.project(before.project_id)
      const links = patch.depends_on !== undefined || patch.merges_into !== undefined || patch.start_from !== undefined
      const merge = patch.status === "ready_for_merge"
      const leaves = before.status === "todo" && patch.status !== undefined && patch.status !== "todo"
      return {
        project,
        running: before.running,
        configs: patch.claude_config_id === undefined ? [] : yield* repo.configs(before.profile_id, project),
        tasks: links || merge ? yield* linkable(before.project_id, namedBy(patch)) : [],
        ...git,
        endOfMergeQueue: merge ? yield* repo.endPosition(before.project_id, "ready_for_merge") : 0,
        leadHolds: leaves && before.lead_id != null ? ((yield* repo.heldBy(before.id))?.key ?? null) : null,
      }
    })

    const penNamed = Effect.fnUntraced(function* (profile: Task["profile_id"], name: string, at: Timestamp) {
      const found = yield* pens.byName(profile, name)
      if (found !== null) return found.id
      const id = PenId.make(yield* random.uuidV4())
      const color = nextPenColor((yield* pens.list(profile)).map((p) => p.color))
      yield* pens.insert({ id, profile_id: profile, name, active: true, color, now: at })
      yield* events.emit({ type: "pens", profile_id: profile, pens: yield* pens.list(profile) })
      return id
    })

    const resolvePen = Effect.fnUntraced(function* (before: Task, patch: TaskPatch, at: Timestamp) {
      const wanted = yield* Effect.fromResult(penWanted(before, patch))
      if (wanted._tag === "Keep") return undefined
      if (wanted._tag === "Out") return null
      if (wanted._tag === "ById") {
        const pen = yield* pens.get(wanted.id)
        if (pen === null || pen.profile_id !== before.profile_id) return yield* new NotFound({ what: "pen", id: wanted.id })
        return pen.id
      }
      return yield* penNamed(before.profile_id, wanted.name, at)
    })

    const createFacts = Effect.fnUntraced(function* (input: NewTask): Effect.fn.Return<CreateFacts, ProjectNotFound | ProfileNotFound | Invalid> {
      if (input.project_id !== undefined) {
        const project = yield* repo.project(input.project_id)
        if (project === null) return yield* new ProjectNotFound({ id: input.project_id })
        const links = input.depends_on !== undefined || input.merges_into !== undefined || input.start_from !== undefined
        return {
          place: { _tag: "Project", project },
          configs: yield* repo.configs(project.profile_id, project),
          tasks: links ? yield* linkable(project.id, namedBy(input)) : [],
        }
      }
      if (input.profile_id === undefined) return yield* new Invalid({ field: "project_id", reason: "give a project_id, or a profile_id" })
      const profile = yield* repo.profile(input.profile_id)
      if (profile === null) return yield* new ProfileNotFound({ id: input.profile_id })
      return {
        place:
          input.group === undefined
            ? { _tag: "Scratch", profile_id: profile.id }
            : { _tag: "Group", profile_id: profile.id, group: input.group, projects: yield* repo.groupProjects(profile.id, input.group.trim()) },
        configs: yield* repo.configs(profile.id, null),
        tasks: [],
      }
    })

    const commit = Effect.fnUntraced(function* (before: Task, columns: TaskColumns, at: Timestamp) {
      yield* repo.write(before.id, columns, at)
      const after = yield* load(before.id)
      yield* events.emit({ type: "task", task: after })
      return after
    })

    const handOn = Effect.fnUntraced(function* (gone: Task, how: "deleted" | "closed", at: Timestamp) {
      if (gone.kind !== "task" || gone.lead_id != null) return []
      const out: Array<Changed> = []
      for (const { id, lead_id } of handOnSet(yield* repo.inSet(leadOf(gone)), gone, how)) {
        const before = yield* load(id).pipe(Effect.orDie)
        out.push({ before, after: yield* commit(before, { lead_id }, at) })
      }
      return out
    })
    const handOnClosed = (before: Task, after: Task, at: Timestamp) =>
      !closedUnmerged(before) && closedUnmerged(after) ? handOn(after, "closed", at) : Effect.succeed<ReadonlyArray<Changed>>([])

    const setProjects = Effect.fnUntraced(function* (lead: ProjectRef, refs: ReadonlyArray<string>) {
      const mine = (yield* repo.projects).filter((p) => p.profile_id === lead.profile_id)
      const out: Array<ProjectRef> = []
      for (const ref of refs.map((r) => r.trim())) {
        const p = mine.find((x) => x.id === ref) ?? mine.find((x) => same(x.key, ref)) ?? mine.find((x) => x.former_keys.some((k) => same(k, ref)))
        if (p === undefined) return yield* new Invalid({ field: "also_in", reason: `no project "${ref}" on this board` })
        if (p.id === lead.id) return yield* new Invalid({ field: "also_in", reason: `${p.name} is the set's own project: name only the others` })
        if (out.some((x) => x.id === p.id)) return yield* new Invalid({ field: "also_in", reason: `${p.name} is named twice` })
        out.push(p)
      }
      return out
    })

    const pickFollowerHarness = Effect.fnUntraced(function* (
      leadConfigId: AgentConfigId | null,
      leadCfg: AgentConfigRow | null,
      followerIds: ReadonlyArray<AgentConfigId>,
      model: string | null | undefined,
    ) {
      const trimmed = model?.trim() ?? ""
      if (leadConfigId === null) {
        if (trimmed === "") return { claude_config_id: undefined, model }
        const rows = (yield* Effect.forEach(followerIds, (id) => agentConfigs.get(id), { concurrency: 1 })).flatMap((r) => (Option.isSome(r) ? [r.value] : []))
        const fallback = rows[0] ?? null
        if (!knownIncompatible(fallback, trimmed)) return { claude_config_id: undefined, model }
        const matching = rows.find((c) => modelCompatibleWith(c, trimmed))
        return matching !== undefined ? { claude_config_id: matching.id, model } : { claude_config_id: undefined, model: null }
      }
      if (followerIds.includes(leadConfigId)) return { claude_config_id: leadConfigId, model }
      const rows = (yield* Effect.forEach(followerIds, (id) => agentConfigs.get(id), { concurrency: 1 })).flatMap((r) => (Option.isSome(r) ? [r.value] : []))
      const sameAgent = leadCfg === null ? undefined : rows.find((c) => c.agent === leadCfg.agent)
      if (sameAgent !== undefined) {
        const dropProxyModel =
          trimmed !== "" && leadCfg !== null && sameAgent.agent === "claude" && hasCustomApi(leadCfg) && !hasCustomApi(sameAgent) && !isClaudeModel(trimmed)
        return { claude_config_id: sameAgent.id, model: dropProxyModel ? null : model }
      }
      const fallback = rows[0] ?? null
      const keepModel = trimmed === "" || (leadCfg !== null && fallback !== null && fallback.agent === leadCfg.agent) || modelCompatibleWith(fallback, trimmed)
      return { claude_config_id: undefined, model: keepModel ? model : null }
    })

    const createSet = Effect.fnUntraced(function* (input: NewTask, also: ReadonlyArray<string>, by: Actor) {
      yield* Effect.fromResult(checkSet(input, also))
      const leadProject = input.project_id === undefined ? null : yield* repo.project(input.project_id)
      if (leadProject === null) return yield* new ProjectNotFound({ id: input.project_id ?? "" })
      const projects = [leadProject, ...(yield* setProjects(leadProject, also))]
      const repos = yield* Effect.forEach(projects, (p) => branches.read(p.id), { concurrency: 1 })
      for (const [i, r] of repos.entries()) {
        const j = repos.findIndex((o) => o.repository === r.repository)
        const [first, second] = [projects[j], projects[i]]
        if (j < i && first !== undefined && second !== undefined)
          return yield* new Invalid({
            field: "also_in",
            reason: `${first.name} and ${second.name} are on the same repository, and a set has one task per repository: leave one out`,
          })
      }
      const fromGit = repos.flatMap((r) => r.branches)
      const at = yield* nowTimestamp
      const createdBy = by._tag === "Agent" && by.task_id !== null ? { created_by: by.task_id } : {}
      const made = yield* db.tx(
        Effect.gen(function* () {
          const planned: Array<{ readonly id: TaskId; readonly row: NewRow }> = []
          const explicitConfig = input.claude_config_id != null && input.claude_config_id.trim() !== ""
          let leadConfigId: AgentConfigId | null = null
          let leadCfg: AgentConfigRow | null = null
          for (const p of projects) {
            const lead = p.id === leadProject.id
            const facts: CreateFacts = lead
              ? yield* createFacts(input)
              : { place: { _tag: "Project", project: p }, configs: yield* repo.configs(p.profile_id, p), tasks: [] }
            const own: NewTask = lead ? input : followerInput(input, p.id, yield* pickFollowerHarness(leadConfigId, leadCfg, facts.configs, input.model))
            const row: NewRow = yield* Effect.fromResult(decideCreate(own, facts, at))
            if (lead && explicitConfig) {
              leadConfigId = row.columns.claude_config_id ?? null
              leadCfg = leadConfigId === null ? null : Option.getOrNull(yield* agentConfigs.get(leadConfigId))
            }
            if (row.columns.use_worktree !== true)
              return yield* new Invalid({
                field: "also_in",
                reason: `${p.name} doesn't use worktrees (it has no git repository, or they're off), so it can't be in a set`,
              })
            planned.push({ id: TaskId.make(yield* random.uuidV4()), row: { ...row, columns: { ...row.columns, ...createdBy } } })
          }
          const [first, ...rest] = planned
          if (first === undefined) return yield* Effect.die("a set with no lead")
          yield* repo.insert(first.id, first.row, at)
          const lead = yield* load(first.id).pipe(Effect.orDie)
          const given = (yield* Effect.forEach(projects, (p) => repo.projectTasks(p.id), { concurrency: 1 }))
            .flat()
            .flatMap((t) => [t.branch, t.set_branch].filter((b): b is string => typeof b === "string" && b !== ""))
          const base = setBranchBase(lead.key, lead.title)
          const branch = freeBranchName(base, [...fromGit, ...given])
          if (branch === null)
            return yield* new Conflict({ reason: "duplicate_name", detail: `${base} and its -2 to -50 are all taken in the set's repositories` })
          const penName = (yield* newTaskPen(lead, input.pen)) ?? (yield* Effect.fromResult(checkPenName(setPenName(lead.title))))
          const pen_id = yield* penNamed(lead.profile_id, penName, at)
          yield* repo.write(lead.id, { set_branch: branch, pen_id }, at)
          for (const { id, row } of rest) yield* repo.insert(id, { ...row, columns: { ...row.columns, lead_id: lead.id, set_branch: branch, pen_id } }, at)
          const all = yield* Effect.forEach(planned, ({ id }) => load(id).pipe(Effect.orDie), { concurrency: 1 })
          for (const task of all) yield* events.emit({ type: "task", task })
          return { lead: yield* load(lead.id).pipe(Effect.orDie), all }
        }),
      )
      yield* offer(
        by,
        made.all.map((after) => ({ before: null, after })),
      )
      return made.lead
    })

    const create = Effect.fn("Tasks.create")(function* (input: NewTask, by: Actor) {
      if (input.also_in !== undefined && input.also_in.length > 0) return yield* createSet(input, input.also_in, by)
      const at = yield* nowTimestamp
      const id = TaskId.make(yield* random.uuidV4())
      const task = yield* db.tx(
        Effect.gen(function* () {
          const row = yield* Effect.fromResult(decideCreate(input, yield* createFacts(input), at))
          const createdBy = by._tag === "Agent" && by.task_id !== null ? { created_by: by.task_id } : {}
          yield* repo.insert(id, { ...row, columns: { ...row.columns, ...createdBy } }, at)
          let created = yield* load(id).pipe(Effect.orDie)
          const pen = yield* newTaskPen(created, input.pen)
          if (pen !== null) {
            yield* repo.write(id, { pen_id: yield* penNamed(created.profile_id, pen, at) }, at)
            created = yield* load(id).pipe(Effect.orDie)
          }
          yield* events.emit({ type: "task", task: created })
          return created
        }),
      )
      yield* offer(by, [{ before: null, after: task }])
      return task
    })

    const update = Effect.fn("Tasks.update")(function* (id: TaskId, patch: TaskPatch, by: Actor) {
      const read = yield* load(id)
      const git = yield* mergeFacts.read(read, patch)
      return yield* locks.withLock(["task", id])(
        Effect.gen(function* () {
          const at = yield* nowTimestamp
          const done = yield* db.tx(
            Effect.gen(function* () {
              const before = yield* load(id)
              if (needsGitFacts(read, patch) && movedOn(read, before))
                return yield* new Conflict({
                  reason: "changed_meanwhile",
                  detail: "the task changed meanwhile (it was moved, started merging, or its branch was made); try again",
                })
              const pen = yield* resolvePen(before, patch, at)
              const decision = yield* Effect.fromResult(decideUpdate(before, patch, { ...(yield* updateFacts(before, patch, git)), pen }, by, at))
              if (Object.keys(decision.columns).length === 0) return { before, after: null, notes: [], set: [] }
              const notes: Array<ChangeNote> = decision.notes.map((text) => ({ level: "info", text }))
              if (decision.columns.merging === true && !before.merging && config.noAgents)
                notes.push({
                  level: "warning",
                  text: "Agents can't run on this host yet (no Claude Code or Codex found), so the task waits in the merge queue until they can",
                })
              const after = yield* commit(before, decision.columns, at)
              return { before, after, notes, set: yield* handOnClosed(before, after, at) }
            }),
          )
          if (done.after === null) return done.before
          yield* offer(by, [done], done.notes)
          yield* offer(by, done.set)
          return done.after
        }),
      )
    })

    const change = Effect.fn("Tasks.change")(function* (id: TaskId, decide: (task: Task) => TaskColumns | null, cause: Actor) {
      return yield* locks.withLock(["task", id])(
        Effect.gen(function* () {
          const at = yield* nowTimestamp
          const done = yield* db.tx(
            Effect.gen(function* () {
              const before = yield* load(id)
              const columns = decide(before)
              if (columns === null) return { before, after: null, set: [] }
              const project = before.project_id === null || columns.pr_url === undefined ? null : yield* repo.project(before.project_id)
              const after = yield* commit(before, deriveColumns(before, columns, at, project?.pr_preview_url ?? null), at)
              return { before, after, set: yield* handOnClosed(before, after, at) }
            }),
          )
          if (done.after === null) return done.before
          yield* offer(cause, [done, ...done.set])
          return done.after
        }),
      )
    })

    const remove = Effect.fn("Tasks.delete")(function* (id: TaskId, _options: { readonly deleteBranch: boolean }, by: Actor) {
      return yield* locks.withLock(["task", id])(
        Effect.gen(function* () {
          const at = yield* nowTimestamp
          const done = yield* db.tx(
            Effect.gen(function* () {
              const gone = yield* load(id)
              if (gone.kind === "task" && gone.task_type === "assistant")
                return yield* new Conflict({ reason: "in_use", detail: "the profile's assistant can't be deleted" })
              const reviews = yield* repo.reviewThreads(id)
              const siblings = gone.project_id === null ? [] : yield* repo.projectTasks(gone.project_id)
              const changed: Array<Changed> = []
              for (const { id: other, columns } of decideDeleted(gone, siblings)) {
                const before = siblings.find((t) => t.id === other)
                if (before !== undefined) changed.push({ before, after: yield* commit(before, deriveColumns(before, columns, at), at) })
              }
              const threads = siblings.filter((t) => t.task_type === "stack" && t.parent_id === id && !changed.some((c) => c.before?.id === t.id))
              changed.push(...(yield* handOn(gone, "deleted", at)))
              yield* repo.delete(id)
              for (const r of [...reviews, ...threads, gone]) yield* events.emit({ type: "task_deleted", id: r.id, project_id: r.project_id })
              changed.push({ before: gone, after: null })
              return changed
            }),
          )
          yield* offer(by, done)
        }),
      )
    })

    return {
      get: Effect.fn("Tasks.get")(function* (id: TaskId) {
        return yield* load(id)
      }),
      list: Effect.fn("Tasks.list")(function* (filter: TaskFilter) {
        if (filter._tag === "ByProject" && (yield* repo.project(filter.project_id)) === null) return yield* new ProjectNotFound({ id: filter.project_id })
        return yield* repo.list(filter)
      }),
      create,
      update,
      change,
      delete: remove,
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type TasksShape = (typeof Tasks)["Service"]
