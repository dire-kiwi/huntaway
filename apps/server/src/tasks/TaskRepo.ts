import { Context, Effect, Layer, Schema, SchemaTransformation } from "effect"
import { SqlClient } from "effect/sql"
import type { SqlError } from "effect/sql"
import {
  AgentConfigId,
  AgentWait,
  BackgroundWork,
  Carries,
  ChangeSummary,
  Context as TaskContext,
  DocumentLabel,
  Effort,
  ExternalLink,
  keyLetter,
  ModelFallback,
  PenId,
  PermissionMode,
  PrChecks,
  ProfileId,
  ProjectId,
  Resolution,
  Review,
  Rewind,
  RunId,
  StartFrom,
  Status,
  SubjectId,
  TaskId,
  TaskKind,
  TaskServer,
  TaskType,
  threadKindOf,
  Timestamp,
  Todo,
  TrackedItem,
  WorktreeState,
} from "@huntaway/contracts"
import type { Steer, Task, TaskFilter } from "@huntaway/contracts"
import { Bit, countOf, encodeColumns, exec, idList, JsonColumn, NullableText, NullableTime, rowsOf, toJson } from "../platform/columns.ts"
import type { ProjectFacts } from "./checks.ts"
import type { NewRow, NumberFamily, TaskColumns } from "./decide.ts"

const Restack = NullableText.pipe(
  Schema.decodeTo(
    Schema.NullOr(Schema.Literals(["due", "conflict"])),
    SchemaTransformation.transform<"due" | "conflict" | null, string | null>({
      decode: (v) => (v === "due" || v === "conflict" ? v : null),
      encode: (v) => v,
    }),
  ),
)

export const MessageSource = Schema.Literals(["user", "agent", "routine", "automation", "board"])
export type MessageSource = typeof MessageSource.Type

export const fromAgent = (source: string, text: string): boolean =>
  source === "agent" || source === "routine" || (source === "automation" && text.trim() !== "")

const QueueRow = Schema.Struct({ text: Schema.String, source: Schema.String, automation_run_id: NullableText })
const SteerRow = Schema.Struct({
  id: Schema.String,
  run_id: RunId,
  text: Schema.String,
  source: Schema.String,
  automation_run_id: NullableText,
  written: Schema.Int,
})

export interface QueuedRow {
  readonly text: string
  readonly source: MessageSource
  readonly automation_run_id: string | null
  readonly hops?: number | undefined
}
export interface SteerRowOf {
  readonly id: string
  readonly run_id: RunId
  readonly text: string
  readonly source: MessageSource
  readonly automation_run_id: string | null
  readonly hops: number
  readonly written: boolean
}

export const QueueRows = Schema.Struct({ text: Schema.String, source: MessageSource, automation_run_id: NullableText, hops: Schema.Int })
const SteerRows = Schema.Struct({
  id: Schema.String,
  run_id: RunId,
  text: Schema.String,
  source: MessageSource,
  automation_run_id: NullableText,
  hops: Schema.Int,
  written: Bit,
})

export const TaskRow = Schema.Struct({
  id: TaskId,
  profile_id: ProfileId,
  project_id: Schema.NullOr(ProjectId),
  kind: TaskKind,
  parent_id: Schema.NullOr(TaskId),
  group_name: NullableText,
  created_by: Schema.NullOr(TaskId),
  lead_id: Schema.NullOr(TaskId),
  learning_subject_id: Schema.NullOr(SubjectId),
  assistant_project_id: Schema.NullOr(ProjectId),
  task_type: Schema.NullOr(TaskType),
  labels: JsonColumn(Schema.Array(DocumentLabel), []),
  work_dir: NullableText,
  document_at: NullableTime,
  number: Schema.Int,
  pen_id: Schema.NullOr(PenId),
  fanout_id: NullableText,
  position: Schema.Finite,
  title: Schema.String,
  title_pinned: Bit,
  description: Schema.String,
  status: Status,
  resolution: Schema.NullOr(Resolution),
  done_at: NullableTime,
  attention_reason: NullableText,
  starred: Bit,
  remind_at: NullableTime,
  reminder: NullableText,
  preview_url: NullableText,
  pr_url: NullableText,
  pr_checks: JsonColumn(Schema.NullOr(PrChecks), null),
  external_links: JsonColumn(Schema.Array(ExternalLink), []),
  todos: JsonColumn(Schema.Array(Todo), []),
  tracked: JsonColumn(Schema.Array(TrackedItem), []),
  context: JsonColumn(Schema.NullOr(TaskContext), null),
  cost_usd: Schema.Finite,
  last_activity_at: Timestamp,
  created_at: Timestamp,
  updated_at: Timestamp,
  use_worktree: Bit,
  worktree_path: NullableText,
  branch: NullableText,
  base_branch: NullableText,
  set_branch: NullableText,
  worktree_state: WorktreeState,
  worktree_error: NullableText,
  start_from: JsonColumn(Schema.NullOr(StartFrom), null),
  merges_into: Schema.NullOr(TaskId),
  carries: JsonColumn(Schema.NullOr(Carries), null),
  restack: Restack,
  github_stack: Schema.NullOr(Schema.Int),
  stack_title: NullableText,
  stack_description: NullableText,
  stack_pinned: Bit,
  stack_run: NullableText,
  merging: Bit,
  remerge: Bit,
  merge_approval: Schema.NullOr(Schema.Literals(["pending", "approved"])),
  depends_on: JsonColumn(Schema.Array(TaskId), []),
  waiting: Bit,
  session_id: NullableText,
  running: Bit,
  run_started_at: NullableTime,
  limit_reset_at: NullableTime,
  model_fallback: JsonColumn(Schema.NullOr(ModelFallback), null),
  agent_wait: JsonColumn(Schema.NullOr(AgentWait), null),
  background_work: JsonColumn(Schema.NullOr(BackgroundWork), null),
  servers: JsonColumn(Schema.Array(TaskServer), []),
  steerable: Bit,
  model: NullableText,
  effort: Schema.NullOr(Effort),
  permission_mode: Schema.NullOr(PermissionMode),
  output_style: NullableText,
  claude_config_id: Schema.NullOr(AgentConfigId),
  auto_allow: JsonColumn(Schema.Array(Schema.String), []),
  review: JsonColumn(Schema.NullOr(Review), null),
  review_unread: Bit,
  settled_at: NullableTime,
  summaries: JsonColumn(Schema.Array(ChangeSummary), []),
  rewind: JsonColumn(Schema.NullOr(Rewind), null),
  project_key: NullableText,
  queue_rows: JsonColumn(Schema.Array(QueueRow), []),
  steer_rows: JsonColumn(Schema.Array(SteerRow), []),
})
export type TaskRow = typeof TaskRow.Type

export const toTask = (row: TaskRow): Task => {
  const { project_key, queue_rows, steer_rows, ...task } = row
  const queued = queue_rows.map((q) => q.text).filter((t) => t !== "")
  const steering = steer_rows.map((s): Steer => {
    const steer: { -readonly [K in keyof Steer]: Steer[K] } = {
      id: s.id,
      text: s.text,
      from_agent: fromAgent(s.source, s.text),
      run_id: s.run_id,
      written: s.written !== 0,
    }
    if (s.automation_run_id !== null) steer.routine_runs = [s.automation_run_id]
    if (s.source === "routine" || s.source === "automation") steer.routine = true
    return steer
  })
  return {
    ...task,
    key: `${keyLetter(threadKindOf(task), project_key)}-${row.number}`,
    queued_message: queued.length === 0 ? null : queued.join("\n\n"),
    steering,
  }
}

const TASK_COLUMNS = Object.keys(TaskRow.fields)
  .filter((k) => k !== "project_key" && k !== "queue_rows" && k !== "steer_rows")
  .map((k) => `t.${k}`)
  .join(", ")
const SELECT_TASK = `SELECT ${TASK_COLUMNS}, p.key AS project_key,
  (SELECT json_group_array(json_object('text', q.text, 'source', q.source, 'automation_run_id', q.automation_run_id)) FROM (SELECT * FROM task_queue WHERE task_id = t.id ORDER BY seq) q) AS queue_rows,
  (SELECT json_group_array(json_object('id', s.id, 'run_id', s.run_id, 'text', s.text, 'source', s.source, 'automation_run_id', s.automation_run_id, 'written', s.written)) FROM (SELECT * FROM task_steers WHERE task_id = t.id ORDER BY seq) s) AS steer_rows
FROM tasks t LEFT JOIN projects p ON p.id = t.project_id`

const decodeTaskRows = rowsOf(TaskRow)
const readTasks = (stmt: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>): Effect.Effect<ReadonlyArray<Task>> =>
  Effect.map(decodeTaskRows(stmt), (rows) => rows.map(toTask))
const first = <A>(effect: Effect.Effect<ReadonlyArray<A>>) => Effect.map(effect, (found) => found[0] ?? null)
const bit = (b: boolean | undefined) => (b === true ? 1 : 0)

const ProjectRow = Schema.Struct({
  id: ProjectId,
  profile_id: ProfileId,
  name: Schema.String,
  key: Schema.String,
  former_keys: JsonColumn(Schema.Array(Schema.String), []),
  archived_at: NullableText,
  base_branch: NullableText,
  use_worktrees: Bit,
  is_git: Bit,
  pr_preview_url: NullableText,
  claude_config_ids: JsonColumn(Schema.NullOr(Schema.Array(AgentConfigId)), null),
})
export interface ProjectRef extends ProjectFacts {
  readonly claude_config_ids: ReadonlyArray<AgentConfigId> | null
}
const toProject = (row: typeof ProjectRow.Type): ProjectRef => ({
  id: row.id,
  profile_id: row.profile_id,
  name: row.name,
  key: row.key,
  former_keys: row.former_keys,
  archived: row.archived_at !== null,
  base_branch: row.base_branch,
  use_worktrees: row.use_worktrees,
  is_git: row.is_git,
  pr_preview_url: row.pr_preview_url,
  claude_config_ids: row.claude_config_ids,
})

const ProfileRow = Schema.Struct({ id: ProfileId, name: Schema.String, claude_config_ids: JsonColumn(Schema.Array(AgentConfigId), []) })
export type ProfileRef = typeof ProfileRow.Type

const WorktreeInFlux = Schema.Struct({ id: TaskId, worktree_state: Schema.Literals(["setting_up", "tearing_down"]), worktree_path: NullableText })
export type WorktreeInFlux = typeof WorktreeInFlux.Type

const TaskState = Schema.Struct({
  id: TaskId,
  kind: TaskKind,
  status: Status,
  running: Bit,
  review: JsonColumn(Schema.NullOr(Review), null),
  attention_reason: NullableText,
})
export type TaskState = typeof TaskState.Type

export interface LostBackground {
  readonly kind: string
  readonly label: string
  readonly running?: boolean | undefined
}
const LostRows = JsonColumn(Schema.Array(Schema.Struct({ kind: Schema.String, label: Schema.String, running: Schema.optional(Schema.Boolean) })), [])
const LearningProjectRow = Schema.Struct({ id: ProjectId, name: Schema.String, key: Schema.String, repo_path: Schema.String })
export type LearningProject = typeof LearningProjectRow.Type

const IN_ALL = "(t.project_id IS NOT NULL OR t.task_type IS NOT 'routine')"
const ALL_ORDER = "ORDER BY t.project_id, t.position, t.created_at"
const familyTypes: { readonly [F in Exclude<NumberFamily, "project" | "group">]: ReadonlyArray<string> } = {
  scratch: ["scratch", "pens", "pen", "learning"],
  assistant: ["assistant", "routine"],
}

const projectRows = rowsOf(ProjectRow)
const profileRows = rowsOf(ProfileRow)
const stringIds = idList(Schema.String)
const taskIds = idList(TaskId)
const projectIds = idList(ProjectId)
const buildModelRows = rowsOf(Schema.Struct({ build_model: NullableText }))
const subjectProjectRows = rowsOf(Schema.Struct({ projects: JsonColumn(Schema.Array(ProjectId), []) }))
const learningProjectRows = rowsOf(LearningProjectRow)
const inFluxRows = rowsOf(WorktreeInFlux)
const stateRows = rowsOf(TaskState)
const queueRows = rowsOf(QueueRows)
const steerRows = rowsOf(SteerRows)
const lostRows = rowsOf(Schema.Struct({ lost: LostRows }))

export class TaskRepo extends Context.Service<TaskRepo>()("huntaway-server/tasks/TaskRepo", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const select = sql.literal(SELECT_TASK)
    const selectProjects = sql.literal(
      "SELECT id, profile_id, name, key, former_keys, archived_at, base_branch, use_worktrees, is_git, pr_preview_url, claude_config_ids FROM projects",
    )

    const ofProject = (project: ProjectId, kind: string) =>
      readTasks(sql`${select} WHERE t.project_id = ${project} AND t.kind = ${kind} ORDER BY t.position, t.created_at`)

    const list = (filter: TaskFilter) => {
      if (filter._tag === "ByProject") return ofProject(filter.project_id, filter.kind ?? "task")
      if (filter._tag === "ByProfile")
        return readTasks(
          sql`${select} WHERE t.profile_id = ${filter.profile_id} AND t.kind = 'task' AND (${bit(filter.include_assistant)} OR t.task_type IS NOT 'assistant')
            AND t.task_type IS NOT 'routine' AND t.task_type IS NOT 'pens' AND t.task_type IS NOT 'pen' ORDER BY t.project_id, t.position`,
        )
      return readTasks(
        sql`${select} WHERE t.profile_id = ${filter.profile_id} AND t.project_id IS NULL AND t.kind = 'task'
          AND (${bit(filter.include_assistant)} OR t.task_type IS NOT 'assistant') AND t.task_type IS NOT 'routine'
          AND (${bit(filter.include_pens)} OR t.task_type IS NOT 'pens') AND (${bit(filter.include_pen_threads)} OR t.task_type IS NOT 'pen') ORDER BY t.position`,
      )
    }

    const endPosition = (project: ProjectId | null, status: Task["status"]) =>
      countOf(sql`SELECT COALESCE(MAX(position), 0) + 1 AS n FROM tasks WHERE project_id IS ${project} AND status = ${status} AND kind = 'task'`)

    const nextNumber = (row: NewRow): Effect.Effect<number> => {
      if (row.family === "project")
        return countOf(sql`UPDATE projects SET next_number = next_number + 1 WHERE id = ${row.project_id} RETURNING next_number - 1 AS n`)
      const which = row.family === "group" ? sql`group_name IS NOT NULL` : sql.in("task_type", familyTypes[row.family])
      return countOf(
        sql`SELECT COALESCE(MAX(number), 0) + 1 AS n FROM tasks WHERE profile_id = ${row.profile_id} AND project_id IS NULL AND kind = 'task' AND ${which}`,
      )
    }

    const insert = Effect.fnUntraced(function* (id: TaskId, row: NewRow, now: Timestamp) {
      const number = yield* nextNumber(row)
      const position = row.columns.position ?? (yield* endPosition(row.project_id, row.columns.status ?? "todo"))
      const values = yield* encodeColumns({
        ...row.columns,
        id,
        profile_id: row.profile_id,
        project_id: row.project_id,
        kind: "task",
        number,
        position,
        last_activity_at: now,
        created_at: now,
        updated_at: now,
      })
      yield* exec(sql`INSERT INTO tasks ${sql.insert(values)}`)
    })

    const write = Effect.fnUntraced(function* (id: TaskId, columns: TaskColumns, now: Timestamp) {
      yield* exec(sql`UPDATE tasks SET ${sql.update(yield* encodeColumns({ ...columns, updated_at: now }))} WHERE id = ${id}`)
    })

    const profile = (id: ProfileId) => first(profileRows(sql`SELECT id, name, claude_config_ids FROM profiles WHERE id = ${id}`))
    const queued = (task: TaskId) => queueRows(sql`SELECT text, source, automation_run_id, hops FROM task_queue WHERE task_id = ${task} ORDER BY seq`)
    const enqueue = (task: TaskId, row: QueuedRow, now: Timestamp) =>
      exec(sql`INSERT INTO task_queue (task_id, text, source, automation_run_id, hops, created_at)
        VALUES (${task}, ${row.text}, ${row.source}, ${row.automation_run_id}, ${row.hops ?? 0}, ${now})`)
    const takeQueued = (task: TaskId) =>
      Effect.gen(function* () {
        const rows = yield* queued(task)
        if (rows.length > 0) yield* exec(sql`DELETE FROM task_queue WHERE task_id = ${task}`)
        return rows
      })
    const steers = (task: TaskId, run?: RunId) =>
      steerRows(sql`SELECT id, run_id, text, source, automation_run_id, hops, written FROM task_steers
          WHERE task_id = ${task} AND (${run ?? null} IS NULL OR run_id = ${run ?? null}) ORDER BY seq`)

    return {
      get: (id: string) => first(readTasks(sql`${select} WHERE t.id = ${id}`)),
      exists: (id: string) => Effect.map(countOf(sql`SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ${id}) AS n`), (n) => n === 1),
      getMany: (ids: ReadonlyArray<string>) => (ids.length === 0 ? Effect.succeed([]) : readTasks(sql`${select} WHERE ${sql.in("t.id", ids)}`)),
      all: readTasks(sql`${select} WHERE ${sql.literal(IN_ALL)} ${sql.literal(ALL_ORDER)}`),
      unstackedPrProjects: projectIds(
        sql`SELECT DISTINCT t.project_id AS id FROM tasks t WHERE t.project_id IS NOT NULL AND t.kind = 'task'
          AND t.status != 'done' AND t.github_stack IS NULL AND t.pr_url IS NOT NULL ORDER BY t.project_id`,
      ),
      worktreesInFlux: inFluxRows(
        sql`SELECT t.id, t.worktree_state, t.worktree_path FROM tasks t
          WHERE t.worktree_state IN ('setting_up', 'tearing_down') AND ${sql.literal(IN_ALL)} ${sql.literal(ALL_ORDER)}`,
      ),
      restacksDue: taskIds(
        sql`SELECT t.id FROM tasks t WHERE t.kind = 'task' AND t.restack = 'due' AND t.status != 'done' AND ${sql.literal(IN_ALL)} ${sql.literal(ALL_ORDER)}`,
      ),
      states: stateRows(
        sql`SELECT t.id, t.kind, t.status, t.running, t.review, t.attention_reason FROM tasks t WHERE ${sql.literal(IN_ALL)} ${sql.literal(ALL_ORDER)}`,
      ),
      list,
      projectTasks: (id: ProjectId) => ofProject(id, "task"),
      inSet: (lead: TaskId) => readTasks(sql`${select} WHERE t.id = ${lead} OR t.lead_id = ${lead} ORDER BY t.lead_id IS NOT NULL, t.created_at, t.rowid`),
      heldBy: (task: TaskId) =>
        first(
          readTasks(sql`${select} WHERE t.id = (SELECT r.task_id FROM run_grants g JOIN runs r ON r.id = g.run_id
            WHERE g.task_id = ${task} AND r.status != 'exited' ORDER BY r.seq LIMIT 1)`),
        ),
      reviewThreads: (id: TaskId) => readTasks(sql`${select} WHERE t.parent_id = ${id} AND t.kind = 'review' ORDER BY t.created_at`),
      byNumber: (project: ProjectId, n: number) =>
        first(readTasks(sql`${select} WHERE t.project_id = ${project} AND t.kind = 'task' AND t.number = ${n} ORDER BY t.position, t.created_at LIMIT 1`)),
      projectlessByNumber: (profileId: ProfileId, family: Exclude<NumberFamily, "project">, n: number) => {
        const which =
          family === "group" ? sql`t.group_name IS NOT NULL` : sql.in("t.task_type", family === "scratch" ? familyTypes.scratch : familyTypes.assistant)
        return first(readTasks(sql`${select} WHERE t.profile_id = ${profileId} AND t.project_id IS NULL AND t.kind = 'task' AND ${which} AND t.number = ${n}`))
      },
      insert,
      write,
      delete: (id: TaskId) =>
        Effect.all(
          [sql`DELETE FROM task_queue WHERE task_id = ${id}`, sql`DELETE FROM task_steers WHERE task_id = ${id}`, sql`DELETE FROM tasks WHERE id = ${id}`],
          { concurrency: 1, discard: true },
        ).pipe(Effect.orDie),
      endPosition,
      finishedLast: (id: ProjectId) =>
        Effect.map(
          stringIds(sql`SELECT t.id AS id FROM tasks t WHERE t.project_id = ${id} AND t.kind = 'task'
            AND (SELECT r.finished FROM runs r WHERE r.task_id = t.id ORDER BY r.seq DESC LIMIT 1) = 1`),
          (ids): ReadonlySet<string> => new Set(ids),
        ),
      project: (id: ProjectId) => first(Effect.map(projectRows(sql`${selectProjects} WHERE id = ${id}`), (found) => found.map(toProject))),
      projects: Effect.map(projectRows(sql`${selectProjects} ORDER BY created_at`), (found) => found.map(toProject)),
      profile,
      profiles: profileRows(sql`SELECT id, name, claude_config_ids FROM profiles ORDER BY created_at`),
      configs: Effect.fnUntraced(function* (profileId: ProfileId, of: ProjectRef | null) {
        const own = of?.claude_config_ids ?? []
        const ids = own.length > 0 ? own : ((yield* profile(profileId))?.claude_config_ids ?? [])
        if (ids.length === 0) return []
        const existing = new Set(yield* stringIds(sql`SELECT id FROM agent_configs WHERE ${sql.in("id", ids)}`))
        return ids.filter((id) => existing.has(id))
      }),
      groupProjects: (profileId: ProfileId, group: string) =>
        countOf(sql`SELECT COUNT(*) AS n FROM projects WHERE profile_id = ${profileId} AND group_name = ${group} AND archived_at IS NULL`),
      learningBuildModel: (thread: TaskId) =>
        Effect.map(buildModelRows(sql`SELECT build_model FROM learning_subjects WHERE task_id = ${thread}`), (found) => found[0]?.build_model?.trim() || null),
      learningProjects: Effect.fnUntraced(function* (thread: TaskId) {
        const ids = (yield* subjectProjectRows(sql`SELECT projects FROM learning_subjects WHERE task_id = ${thread}`))[0]?.projects ?? []
        if (ids.length === 0) return []
        const found = yield* learningProjectRows(sql`SELECT id, name, key, repo_path FROM projects WHERE ${sql.in("id", ids)} AND archived_at IS NULL`)
        return ids.flatMap((id) => found.filter((p) => p.id === id))
      }),
      queued,
      enqueue,
      takeQueued,
      queueAhead: (task: TaskId, rows: ReadonlyArray<QueuedRow>, now: Timestamp) =>
        Effect.gen(function* () {
          if (rows.length === 0) return
          const later = yield* takeQueued(task)
          for (const row of [...rows, ...later]) yield* enqueue(task, row, now)
        }),
      steers,
      addSteer: (task: TaskId, row: Omit<SteerRowOf, "written">, now: Timestamp) =>
        exec(sql`INSERT INTO task_steers (id, seq, task_id, run_id, text, source, automation_run_id, hops, written, created_at)
          VALUES (${row.id}, (SELECT COALESCE(MAX(seq), 0) + 1 FROM task_steers WHERE task_id = ${task}), ${task}, ${row.run_id}, ${row.text},
            ${row.source}, ${row.automation_run_id}, ${row.hops}, 0, ${now})`),
      steerWritten: (id: string) => exec(sql`UPDATE task_steers SET written = 1 WHERE id = ${id}`),
      takeSteer: (task: TaskId, id: string) =>
        Effect.gen(function* () {
          const found = (yield* steers(task)).find((s) => s.id === id) ?? null
          if (found !== null) yield* exec(sql`DELETE FROM task_steers WHERE id = ${id}`)
          return found
        }),
      takeSteers: (task: TaskId, run?: RunId) =>
        Effect.gen(function* () {
          const rows = yield* steers(task, run)
          for (const row of rows) yield* exec(sql`DELETE FROM task_steers WHERE id = ${row.id}`)
          return rows
        }),
      lostBackground: (task: TaskId) => Effect.map(lostRows(sql`SELECT lost_background AS lost FROM tasks WHERE id = ${task}`), (r) => r[0]?.lost ?? []),
      setLostBackground: (task: TaskId, lost: ReadonlyArray<LostBackground>) =>
        Effect.flatMap(lost.length === 0 ? Effect.succeed(null) : toJson(lost.slice(-10)), (text) =>
          exec(sql`UPDATE tasks SET lost_background = ${text} WHERE id = ${task}`),
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type TaskRepoShape = (typeof TaskRepo)["Service"]
