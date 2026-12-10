import { Bit, JsonColumn, rowsOf } from "../platform/columns.ts"
import { Context, Effect, Layer, Schema, SchemaTransformation } from "effect"
import { SqlClient, SqlSchema } from "effect/sql"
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
import type { ProjectFacts } from "./checks.ts"
import type { NewRow, NumberFamily, TaskColumns } from "./decide.ts"

// The `tasks` table and the queue and steer rows that hang off it (docs/plan/04-database.md, Access). Single
// statements and small groups; `SqlError` and `SchemaError` are defects. Nothing here waits: no process, network, file
// system or sleep (a transaction holds the one connection).

// ---- columns ----------------------------------------------------------------------------------------------------

const encodeJsonText = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))
/** A value as JSON text. */
const encodeJson = (value: unknown) => encodeJsonText(value).pipe(Effect.orDie)

/** `restack`: `due` or `conflict`; anything else reads as null. */
const Restack = Schema.NullOr(Schema.String).pipe(
  Schema.decodeTo(
    Schema.NullOr(Schema.Literals(["due", "conflict"])),
    SchemaTransformation.transform<"due" | "conflict" | null, string | null>({
      decode: (v) => (v === "due" || v === "conflict" ? v : null),
      encode: (v) => v,
    }),
  ),
)

const Text = Schema.NullOr(Schema.String)
const Time = Schema.NullOr(Timestamp)

/**
 * Who sent a message for a task's agent (docs/plan/04-database.md, The queue and steers): the user, another agent
 * (`send_to_task`), a routine (the assistant's), a project automation, or the board itself at the user's asking.
 */
export const MessageSource = Schema.Literals(["user", "agent", "routine", "automation", "board"])
export type MessageSource = typeof MessageSource.Type

/**
 * Whether a message counts as another agent's rather than the user's (the old `from_agent`): another agent's, a
 * routine's, and an automation's with text (one with none only starts the task it made).
 */
export const fromAgent = (source: string, text: string): boolean =>
  source === "agent" || source === "routine" || (source === "automation" && text.trim() !== "")

/** A message waiting for the task's next run (`task_queue`). */
const QueueRow = Schema.Struct({ text: Schema.String, source: Schema.String, automation_run_id: Text })
/** A message steered into a live run (`task_steers`). */
const SteerRow = Schema.Struct({
  id: Schema.String,
  run_id: RunId,
  text: Schema.String,
  source: Schema.String,
  automation_run_id: Text,
  written: Schema.Int,
})

/** A queued message as its row has it. */
export interface QueuedRow {
  readonly text: string
  readonly source: MessageSource
  readonly automation_run_id: string | null
  /** How many agent-to-agent messages led to it (docs/plan/07-agents.md, Hops between agents); 0 when not given. */
  readonly hops?: number | undefined
}

/** A steered message as its row has it. */
export interface SteerRowOf {
  readonly id: string
  readonly run_id: RunId
  readonly text: string
  readonly source: MessageSource
  readonly automation_run_id: string | null
  readonly hops: number
  readonly written: boolean
}

/** A `task_queue` row as the queue is read (`queued`). */
export const QueueRows = Schema.Struct({ text: Schema.String, source: MessageSource, automation_run_id: Text, hops: Schema.Int })
const SteerRows = Schema.Struct({
  id: Schema.String,
  run_id: RunId,
  text: Schema.String,
  source: MessageSource,
  automation_run_id: Text,
  hops: Schema.Int,
  written: Bit,
})

/** A row of `tasks`, with its project's key and its queue and steer rows (`SELECT_TASK`). */
export const TaskRow = Schema.Struct({
  id: TaskId,
  profile_id: ProfileId,
  project_id: Schema.NullOr(ProjectId),
  kind: TaskKind,
  parent_id: Schema.NullOr(TaskId),
  group_name: Text,
  created_by: Schema.NullOr(TaskId),
  lead_id: Schema.NullOr(TaskId),
  learning_subject_id: Schema.NullOr(SubjectId),
  assistant_project_id: Schema.NullOr(ProjectId),
  task_type: Schema.NullOr(TaskType),
  labels: JsonColumn(Schema.Array(DocumentLabel), []),
  work_dir: Text,
  document_at: Time,
  number: Schema.Int,
  pen_id: Schema.NullOr(PenId),
  fanout_id: Text,
  position: Schema.Finite,
  title: Schema.String,
  title_pinned: Bit,
  description: Schema.String,
  status: Status,
  resolution: Schema.NullOr(Resolution),
  done_at: Time,
  attention_reason: Text,
  starred: Bit,
  remind_at: Time,
  reminder: Text,
  preview_url: Text,
  pr_url: Text,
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
  worktree_path: Text,
  branch: Text,
  base_branch: Text,
  set_branch: Text,
  worktree_state: WorktreeState,
  worktree_error: Text,
  start_from: JsonColumn(Schema.NullOr(StartFrom), null),
  merges_into: Schema.NullOr(TaskId),
  carries: JsonColumn(Schema.NullOr(Carries), null),
  restack: Restack,
  github_stack: Schema.NullOr(Schema.Int),
  stack_title: Text,
  stack_description: Text,
  stack_pinned: Bit,
  stack_run: Text,
  merging: Bit,
  remerge: Bit,
  merge_approval: Schema.NullOr(Schema.Literals(["pending", "approved"])),
  depends_on: JsonColumn(Schema.Array(TaskId), []),
  waiting: Bit,
  session_id: Text,
  running: Bit,
  run_started_at: Time,
  limit_reset_at: Time,
  model_fallback: JsonColumn(Schema.NullOr(ModelFallback), null),
  agent_wait: JsonColumn(Schema.NullOr(AgentWait), null),
  background_work: JsonColumn(Schema.NullOr(BackgroundWork), null),
  servers: JsonColumn(Schema.Array(TaskServer), []),
  steerable: Bit,
  model: Text,
  effort: Schema.NullOr(Effort),
  permission_mode: Schema.NullOr(PermissionMode),
  output_style: Text,
  claude_config_id: Schema.NullOr(AgentConfigId),
  auto_allow: JsonColumn(Schema.Array(Schema.String), []),
  review: JsonColumn(Schema.NullOr(Review), null),
  review_unread: Bit,
  settled_at: Time,
  summaries: JsonColumn(Schema.Array(ChangeSummary), []),
  rewind: JsonColumn(Schema.NullOr(Rewind), null),
  project_key: Text,
  queue_rows: JsonColumn(Schema.Array(QueueRow), []),
  steer_rows: JsonColumn(Schema.Array(SteerRow), []),
})
export type TaskRow = typeof TaskRow.Type

/**
 * The wire `Task` of a row (docs/plan/04-database.md, The queue and steers): its key from its project's key and number
 * (or `G-`, `S-`, `A-`, `keyLetter`), `queued_message` the queue's texts joined with a blank line, and `steering` the
 * steer rows. Who sent a steer: `from_agent` when another agent did, `routine` for an automation's.
 */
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

/** The columns of `tasks` a `TaskRow` reads (not, say, `context_detail` or `lost_background`, which are read on their own). */
const TASK_COLUMNS = Object.keys(TaskRow.fields)
  .filter((k) => k !== "project_key" && k !== "queue_rows" && k !== "steer_rows")
  .map((k) => `t.${k}`)
  .join(", ")

const SELECT_TASK = `SELECT ${TASK_COLUMNS}, p.key AS project_key,
  (SELECT json_group_array(json_object('text', q.text, 'source', q.source, 'automation_run_id', q.automation_run_id))
     FROM (SELECT * FROM task_queue WHERE task_id = t.id ORDER BY seq) q) AS queue_rows,
  (SELECT json_group_array(json_object('id', s.id, 'run_id', s.run_id, 'text', s.text, 'source', s.source,
                                       'automation_run_id', s.automation_run_id, 'written', s.written))
     FROM (SELECT * FROM task_steers WHERE task_id = t.id ORDER BY seq) s) AS steer_rows
FROM tasks t LEFT JOIN projects p ON p.id = t.project_id`

/** Columns as SQLite keeps them: booleans as 0/1, lists and objects as JSON text. */
const columnsToSql = Effect.fnUntraced(function* (columns: TaskColumns) {
  const out: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(columns)) {
    if (v === undefined) continue
    out[k] = typeof v === "boolean" ? (v ? 1 : 0) : v !== null && typeof v === "object" ? yield* encodeJson(v) : v
  }
  return out
})

/** The rows a statement returns, as tasks. */
const taskRows = <Req extends Schema.Constraint>(Request: Req, execute: (r: Req["Encoded"]) => Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>) => {
  const find = SqlSchema.findAll({ Request, Result: TaskRow, execute })
  return (r: Req["Type"]) => Effect.map(find(r), (found) => found.map(toTask)).pipe(Effect.orDie)
}
const first = <A>(effect: Effect.Effect<ReadonlyArray<A>>) => Effect.map(effect, (found) => found[0] ?? null)
const bit = (b: boolean | undefined) => (b === true ? 1 : 0)

// ---- the other rows a task's rules read -------------------------------------------------------------------------

const ProjectRow = Schema.Struct({
  id: ProjectId,
  profile_id: ProfileId,
  name: Schema.String,
  key: Schema.String,
  former_keys: JsonColumn(Schema.Array(Schema.String), []),
  archived_at: Text,
  base_branch: Text,
  use_worktrees: Bit,
  is_git: Bit,
  pr_preview_url: Text,
  claude_config_ids: JsonColumn(Schema.NullOr(Schema.Array(AgentConfigId)), null),
})

/** A project, as a task's rules read it. */
export interface ProjectRef extends ProjectFacts {
  /** Its own configs, which override its profile's when not empty. */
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

const Count = Schema.Struct({ n: Schema.Finite })
const Id = Schema.Struct({ id: Schema.String })
const TaskIdRow = Schema.Struct({ id: TaskId })
const ProjectIdRow = Schema.Struct({ id: ProjectId })

/** A task whose worktree a stopped server left half set up or half removed (`worktreesInFlux`). */
const WorktreeInFlux = Schema.Struct({ id: TaskId, worktree_state: Schema.Literals(["setting_up", "tearing_down"]), worktree_path: Text })
export type WorktreeInFlux = typeof WorktreeInFlux.Type

/** What tells whether a change of a task notifies (Push's `taskEvent`), as its row has it (`states`). */
const TaskState = Schema.Struct({
  id: TaskId,
  kind: TaskKind,
  status: Status,
  running: Bit,
  review: JsonColumn(Schema.NullOr(Review), null),
  attention_reason: Text,
})
export type TaskState = typeof TaskState.Type

/** The tasks `all` reads: every one but the routine threads. */
const IN_ALL = "(t.project_id IS NOT NULL OR t.task_type IS NOT 'routine')"
/** `all`'s order. */
const ALL_ORDER = "ORDER BY t.project_id, t.position, t.created_at"

/**
 * The task types numbered together in a profile: `S-` for scratch tasks, the pens threads and the threads of learning
 * subjects of no project (HE-135), `A-` for the assistant and its routines.
 */
const familyTypes: { readonly [F in Exclude<NumberFamily, "project" | "group">]: ReadonlyArray<string> } = {
  scratch: ["scratch", "pens", "pen", "learning"],
  assistant: ["assistant", "routine"],
}

export interface TaskRepoShape {
  readonly get: (id: string) => Effect.Effect<Task | null>
  /** Whether the task is there, without reading it. */
  readonly exists: (id: string) => Effect.Effect<boolean>
  readonly getMany: (ids: ReadonlyArray<string>) => Effect.Effect<ReadonlyArray<Task>>
  /**
   * Every task a client keeps, in one read (the board's snapshot): what the old client's `loadAll` loaded. Every
   * project's tasks and review threads, and every profile's tasks in no project with its assistant, pens thread and
   * pens' threads; not the routine threads. Unlike `loadAll`, archived projects' tasks too: the client keeps them off
   * the board, and unarchiving a project then shows them with no load beside the stream.
   */
  readonly all: Effect.Effect<ReadonlyArray<Task>>
  // What a startup reconciler acts on, of the tasks `all` reads, without reading and decoding every task.
  /** The projects with a task not done whose pull request isn't in a GitHub stack (`GhStacks.linkAll`). */
  readonly unstackedPrProjects: Effect.Effect<ReadonlyArray<ProjectId>>
  /** The tasks whose worktree is being set up or removed (`Worktrees.recover`), in `all`'s order. */
  readonly worktreesInFlux: Effect.Effect<ReadonlyArray<WorktreeInFlux>>
  /** The tasks not done with a restack due (`Restack.resume`), in `all`'s order. */
  readonly restacksDue: Effect.Effect<ReadonlyArray<TaskId>>
  /** Every task's state as far as a notification depends on it (Push's baseline). */
  readonly states: Effect.Effect<ReadonlyArray<TaskState>>
  /** The old list queries: review threads only when a project's are asked for; never the routine threads. */
  readonly list: (filter: TaskFilter) => Effect.Effect<ReadonlyArray<Task>>
  /** A project's tasks (not its review threads), in board order. */
  readonly projectTasks: (project: ProjectId) => Effect.Effect<ReadonlyArray<Task>>
  /** A set across repositories (HE-117): its lead `lead`, then the tasks that name it in `lead_id` in the order they were made. */
  readonly inSet: (lead: TaskId) => Effect.Effect<ReadonlyArray<Task>>
  /**
   * HE-118: the set's lead whose live run was given `task`'s worktree as it started (`RunRepo.grant`), or null: while it
   * is, the task's own agent doesn't start and it stays in To do.
   */
  readonly heldBy: (task: TaskId) => Effect.Effect<Task | null>
  /** The review, summary and workflow-step threads under a task. */
  readonly reviewThreads: (id: TaskId) => Effect.Effect<ReadonlyArray<Task>>
  /** A project's task by number (its key's `n`), or a profile's projectless task by family and number. */
  readonly byNumber: (project: ProjectId, n: number) => Effect.Effect<Task | null>
  readonly projectlessByNumber: (profile: ProfileId, family: Exclude<NumberFamily, "project">, n: number) => Effect.Effect<Task | null>
  /** Adds a task, numbered (its project's next number, or the next of its family in its profile) and placed last in its column. */
  readonly insert: (id: TaskId, row: NewRow, now: Timestamp) => Effect.Effect<void>
  /** Writes columns, and `updated_at`. */
  readonly write: (id: TaskId, columns: TaskColumns, now: Timestamp) => Effect.Effect<void>
  /** Deletes the task's queue and steer rows, then the row (the database cascades to its threads, runs and the rest). */
  readonly delete: (id: TaskId) => Effect.Effect<void>
  /** A position after every task in a column. */
  readonly endPosition: (project: ProjectId | null, status: Task["status"]) => Effect.Effect<number>
  /** A project's tasks whose latest run said it finished (`finish_work`): a merge handed to a workflow (`lanes.ts` `isHandoff`). */
  readonly finishedLast: (project: ProjectId) => Effect.Effect<ReadonlySet<string>>
  readonly project: (id: ProjectId) => Effect.Effect<ProjectRef | null>
  readonly projects: Effect.Effect<ReadonlyArray<ProjectRef>>
  readonly profile: (id: ProfileId) => Effect.Effect<ProfileRef | null>
  /** Every profile, oldest first. */
  readonly profiles: Effect.Effect<ReadonlyArray<ProfileRef>>
  /** The configs a thread may use (huntaway's `available_configs`): its project's if it has any, else its profile's, that exist. */
  readonly configs: (profile: ProfileId, project: ProjectRef | null) => Effect.Effect<ReadonlyArray<AgentConfigId>>
  /** How many of a profile's projects that aren't archived are in a group. */
  readonly groupProjects: (profile: ProfileId, group: string) => Effect.Effect<number>
  /**
   * HE-134: the model the subject of a learning thread has its guide and questions built on (`learning_subjects.build_model`),
   * if it has one; null for any other task. Read here, above the learning area, for the thread's launch, which is above
   * it too (docs/plan/16-learning.md, "Two models").
   */
  readonly learningBuildModel: (thread: TaskId) => Effect.Effect<string | null>
  /**
   * HE-138: the other projects the subject of a learning thread has it read (`learning_subjects.projects`), in the order
   * given, without those deleted or archived since; none for any other task. Read here for its launch and its prompt.
   */
  readonly learningProjects: (thread: TaskId) => Effect.Effect<ReadonlyArray<LearningProject>>

  // The queue and steers (docs/plan/04-database.md): the rows the task's `queued_message` and `steering` are read from.
  /** The messages queued for the task's next run, in order. */
  readonly queued: (task: TaskId) => Effect.Effect<ReadonlyArray<QueuedRow>>
  /** Queue a message after the others. */
  readonly enqueue: (task: TaskId, row: QueuedRow, now: Timestamp) => Effect.Effect<void>
  /** Take every queued message: they are deleted and returned, in order. */
  readonly takeQueued: (task: TaskId) => Effect.Effect<ReadonlyArray<QueuedRow>>
  /** Queue `rows` ahead of whatever is queued now. */
  readonly queueAhead: (task: TaskId, rows: ReadonlyArray<QueuedRow>, now: Timestamp) => Effect.Effect<void>
  /** The messages steered into a run of the task (all runs' if none is named), in the order they were sent. */
  readonly steers: (task: TaskId, run?: RunId) => Effect.Effect<ReadonlyArray<SteerRowOf>>
  /** A message steered into run `row.run_id`, not written to its input yet. */
  readonly addSteer: (task: TaskId, row: Omit<SteerRowOf, "written">, now: Timestamp) => Effect.Effect<void>
  /** The steer was written to its run's input. */
  readonly steerWritten: (id: string) => Effect.Effect<void>
  /** Takes the steer away (its agent took it in): returned, or null when there was none by that id for the task. */
  readonly takeSteer: (task: TaskId, id: string) => Effect.Effect<SteerRowOf | null>
  /** Takes away the steers of `run` (every run's if none is named), returning them in order. */
  readonly takeSteers: (task: TaskId, run?: RunId) => Effect.Effect<ReadonlyArray<SteerRowOf>>
  /** The background work its last runs' ends stopped that its agent hasn't been told of (`lost_background`). */
  readonly lostBackground: (task: TaskId) => Effect.Effect<ReadonlyArray<LostBackground>>
  /** Set it (the latest ten), or clear it with an empty list. */
  readonly setLostBackground: (task: TaskId, lost: ReadonlyArray<LostBackground>) => Effect.Effect<void>
}

/**
 * A piece of background work a run's end stopped: what it was, and a line about it; `running` for a dev server the board
 * left running as it ended the run at its turn's end (HA-409).
 */
export interface LostBackground {
  readonly kind: string
  readonly label: string
  readonly running?: boolean | undefined
}
const LostRows = JsonColumn(Schema.Array(Schema.Struct({ kind: Schema.String, label: Schema.String, running: Schema.optional(Schema.Boolean) })), [])

// Each row schema's reader, its decoder made once.
const projectRows = rowsOf(ProjectRow)
const profileRows = rowsOf(ProfileRow)
const idRows = rowsOf(Id)
const buildModelRows = rowsOf(Schema.Struct({ build_model: Text }))
const subjectProjectRows = rowsOf(Schema.Struct({ projects: JsonColumn(Schema.Array(ProjectId), []) }))
const LearningProjectRow = Schema.Struct({ id: ProjectId, name: Schema.String, key: Schema.String, repo_path: Schema.String })
/** HE-138: a project a learning thread reads besides its own. */
export type LearningProject = typeof LearningProjectRow.Type
const learningProjectRows = rowsOf(LearningProjectRow)
const taskIdRows = rowsOf(TaskIdRow)
const projectIdRows = rowsOf(ProjectIdRow)
const inFluxRows = rowsOf(WorktreeInFlux)
const stateRows = rowsOf(TaskState)
const queueRows = rowsOf(QueueRows)
const steerRows = rowsOf(SteerRows)
const lostRows = rowsOf(Schema.Struct({ lost: LostRows }))
const countRows = rowsOf(Count)
/** The `n` of a statement's first row. */
const count = (statement: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>) => Effect.map(countRows(statement), (found) => found[0]?.n ?? 0)

/** The repository of tasks. */
export class TaskRepo extends Context.Service<TaskRepo, TaskRepoShape>()("huntaway-server/tasks/TaskRepo") {
  static readonly layer = Layer.effect(
    TaskRepo,
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient
      const select = sql.literal(SELECT_TASK)

      const byId = taskRows(Schema.String, (id) => sql`${select} WHERE t.id = ${id}`)
      const everything = taskRows(Schema.Void, () => sql`${select} WHERE ${sql.literal(IN_ALL)} ${sql.literal(ALL_ORDER)}`)
      const byIds = taskRows(Schema.Array(Schema.String), (ids) => sql`${select} WHERE ${sql.in("t.id", ids)}`)
      const ofProject = taskRows(
        Schema.Struct({ project: Schema.String, kind: Schema.String }),
        ({ project, kind }) => sql`${select} WHERE t.project_id = ${project} AND t.kind = ${kind} ORDER BY t.position, t.created_at`,
      )
      // The profile's tasks in every project and none, without its routine threads and pens threads, and without its
      // assistant unless asked for.
      const ofProfile = taskRows(
        Schema.Struct({ profile: Schema.String, assistant: Schema.Int }),
        ({ profile, assistant }) =>
          sql`${select} WHERE t.profile_id = ${profile} AND t.kind = 'task' AND (${assistant} OR t.task_type IS NOT 'assistant')
            AND t.task_type IS NOT 'routine' AND t.task_type IS NOT 'pens' AND t.task_type IS NOT 'pen'
            ORDER BY t.project_id, t.position`,
      )
      // The profile's tasks in no project: group and scratch tasks, and the assistant, the pens thread and the pens'
      // own threads when asked for. Never the routine threads.
      const projectless = taskRows(
        Schema.Struct({ profile: Schema.String, assistant: Schema.Int, pens: Schema.Int, penThreads: Schema.Int }),
        ({ profile, assistant, pens, penThreads }) =>
          sql`${select} WHERE t.profile_id = ${profile} AND t.project_id IS NULL AND t.kind = 'task'
            AND (${assistant} OR t.task_type IS NOT 'assistant') AND t.task_type IS NOT 'routine'
            AND (${pens} OR t.task_type IS NOT 'pens') AND (${penThreads} OR t.task_type IS NOT 'pen')
            ORDER BY t.position`,
      )
      const set = taskRows(
        Schema.String,
        (lead) => sql`${select} WHERE t.id = ${lead} OR t.lead_id = ${lead} ORDER BY t.lead_id IS NOT NULL, t.created_at, t.rowid`,
      )
      const heldByLead = taskRows(
        Schema.String,
        (task) => sql`${select} WHERE t.id = (SELECT r.task_id FROM run_grants g JOIN runs r ON r.id = g.run_id
          WHERE g.task_id = ${task} AND r.status != 'exited' ORDER BY r.seq LIMIT 1)`,
      )
      const reviews = taskRows(Schema.String, (id) => sql`${select} WHERE t.parent_id = ${id} AND t.kind = 'review' ORDER BY t.created_at`)
      const numbered = taskRows(
        Schema.Struct({ project: Schema.String, n: Schema.Int }),
        ({ project, n }) => sql`${select} WHERE t.project_id = ${project} AND t.kind = 'task' AND t.number = ${n} ORDER BY t.position, t.created_at LIMIT 1`,
      )
      const projectlessNumbered = taskRows(Schema.Struct({ profile: Schema.String, family: Schema.String, n: Schema.Int }), ({ profile, family, n }) => {
        const which =
          family === "group" ? sql`t.group_name IS NOT NULL` : sql.in("t.task_type", family === "scratch" ? familyTypes.scratch : familyTypes.assistant)
        return sql`${select} WHERE t.profile_id = ${profile} AND t.project_id IS NULL AND t.kind = 'task' AND ${which} AND t.number = ${n}`
      })

      const list = (filter: TaskFilter) => {
        if (filter._tag === "ByProject") return ofProject({ project: filter.project_id, kind: filter.kind ?? "task" })
        if (filter._tag === "ByProfile") return ofProfile({ profile: filter.profile_id, assistant: bit(filter.include_assistant) })
        return projectless({
          profile: filter.profile_id,
          assistant: bit(filter.include_assistant),
          pens: bit(filter.include_pens),
          penThreads: bit(filter.include_pen_threads),
        })
      }

      const endPosition = (project: ProjectId | null, status: Task["status"]) =>
        count(sql`SELECT COALESCE(MAX(position), 0) + 1 AS n FROM tasks WHERE project_id IS ${project} AND status = ${status} AND kind = 'task'`)

      // A project's next number, kept on the project so numbers are never reused; else the next of the task's family
      // among the profile's tasks in no project (a deleted highest number is used again, as before).
      const nextNumber = (row: NewRow): Effect.Effect<number> => {
        if (row.family === "project") {
          return count(sql`UPDATE projects SET next_number = next_number + 1 WHERE id = ${row.project_id} RETURNING next_number - 1 AS n`)
        }
        const which = row.family === "group" ? sql`group_name IS NOT NULL` : sql.in("task_type", familyTypes[row.family])
        return count(sql`SELECT COALESCE(MAX(number), 0) + 1 AS n FROM tasks
          WHERE profile_id = ${row.profile_id} AND project_id IS NULL AND kind = 'task' AND ${which}`)
      }

      const insert = Effect.fnUntraced(function* (id: TaskId, row: NewRow, now: Timestamp) {
        const number = yield* nextNumber(row)
        const position = row.columns.position ?? (yield* endPosition(row.project_id, row.columns.status ?? "todo"))
        const values = {
          ...(yield* columnsToSql(row.columns)),
          id,
          profile_id: row.profile_id,
          project_id: row.project_id,
          kind: "task",
          number,
          position,
          last_activity_at: now,
          created_at: now,
          updated_at: now,
        }
        yield* sql`INSERT INTO tasks ${sql.insert(values)}`.pipe(Effect.orDie)
      })

      const write = Effect.fnUntraced(function* (id: TaskId, columns: TaskColumns, now: Timestamp) {
        const values = { ...(yield* columnsToSql(columns)), updated_at: now }
        yield* sql`UPDATE tasks SET ${sql.update(values)} WHERE id = ${id}`.pipe(Effect.orDie)
      })

      const remove = (id: TaskId) =>
        Effect.all(
          [sql`DELETE FROM task_queue WHERE task_id = ${id}`, sql`DELETE FROM task_steers WHERE task_id = ${id}`, sql`DELETE FROM tasks WHERE id = ${id}`],
          { concurrency: 1, discard: true },
        ).pipe(Effect.orDie)

      const selectProjects = sql.literal(
        "SELECT id, profile_id, name, key, former_keys, archived_at, base_branch, use_worktrees, is_git, pr_preview_url, claude_config_ids FROM projects",
      )
      const project = (id: ProjectId) => first(Effect.map(projectRows(sql`${selectProjects} WHERE id = ${id}`), (found) => found.map(toProject)))
      const projects = Effect.map(projectRows(sql`${selectProjects} ORDER BY created_at`), (found) => found.map(toProject))
      const profile = (id: ProfileId) => first(profileRows(sql`SELECT id, name, claude_config_ids FROM profiles WHERE id = ${id}`))
      const profiles = profileRows(sql`SELECT id, name, claude_config_ids FROM profiles ORDER BY created_at`)

      const configs = Effect.fnUntraced(function* (profileId: ProfileId, of: ProjectRef | null) {
        const own = of?.claude_config_ids ?? []
        const ids = own.length > 0 ? own : ((yield* profile(profileId))?.claude_config_ids ?? [])
        if (ids.length === 0) return []
        const existing = new Set((yield* idRows(sql`SELECT id FROM agent_configs WHERE ${sql.in("id", ids)}`)).map((r) => r.id))
        return ids.filter((id) => existing.has(id))
      })

      const groupProjects = (profileId: ProfileId, group: string) =>
        count(sql`SELECT COUNT(*) AS n FROM projects WHERE profile_id = ${profileId} AND group_name = ${group} AND archived_at IS NULL`)

      const learningBuildModel = (thread: TaskId) =>
        Effect.map(buildModelRows(sql`SELECT build_model FROM learning_subjects WHERE task_id = ${thread}`), (found) => {
          const model = found[0]?.build_model?.trim() ?? ""
          return model === "" ? null : model
        })

      const learningProjects = Effect.fnUntraced(function* (thread: TaskId) {
        const ids = (yield* subjectProjectRows(sql`SELECT projects FROM learning_subjects WHERE task_id = ${thread}`))[0]?.projects ?? []
        if (ids.length === 0) return []
        const found = yield* learningProjectRows(sql`SELECT id, name, key, repo_path FROM projects WHERE ${sql.in("id", ids)} AND archived_at IS NULL`)
        return ids.flatMap((id) => found.filter((p) => p.id === id))
      })

      const queued = (task: TaskId) => queueRows(sql`SELECT text, source, automation_run_id, hops FROM task_queue WHERE task_id = ${task} ORDER BY seq`)
      const enqueue = (task: TaskId, row: QueuedRow, now: Timestamp) =>
        sql`INSERT INTO task_queue (task_id, text, source, automation_run_id, hops, created_at)
          VALUES (${task}, ${row.text}, ${row.source}, ${row.automation_run_id}, ${row.hops ?? 0}, ${now})`.pipe(Effect.asVoid, Effect.orDie)
      const takeQueued = (task: TaskId) =>
        Effect.gen(function* () {
          const rows = yield* queued(task)
          if (rows.length > 0) yield* sql`DELETE FROM task_queue WHERE task_id = ${task}`.pipe(Effect.orDie)
          return rows
        })
      // Ahead: what is queued now goes back behind them, so that the order is by seq.
      const queueAhead = (task: TaskId, rows: ReadonlyArray<QueuedRow>, now: Timestamp) =>
        Effect.gen(function* () {
          if (rows.length === 0) return
          const later = yield* takeQueued(task)
          for (const row of [...rows, ...later]) yield* enqueue(task, row, now)
        })
      const steers = (task: TaskId, run?: RunId) =>
        steerRows(sql`SELECT id, run_id, text, source, automation_run_id, hops, written FROM task_steers
            WHERE task_id = ${task} AND (${run ?? null} IS NULL OR run_id = ${run ?? null}) ORDER BY seq`)
      const addSteer = (task: TaskId, row: Omit<SteerRowOf, "written">, now: Timestamp) =>
        sql`INSERT INTO task_steers (id, seq, task_id, run_id, text, source, automation_run_id, hops, written, created_at)
          VALUES (${row.id}, (SELECT COALESCE(MAX(seq), 0) + 1 FROM task_steers WHERE task_id = ${task}), ${task}, ${row.run_id}, ${row.text},
            ${row.source}, ${row.automation_run_id}, ${row.hops}, 0, ${now})`.pipe(Effect.asVoid, Effect.orDie)
      const takeSteer = (task: TaskId, id: string) =>
        Effect.gen(function* () {
          const found = (yield* steers(task)).find((s) => s.id === id) ?? null
          if (found !== null) yield* sql`DELETE FROM task_steers WHERE id = ${id}`.pipe(Effect.orDie)
          return found
        })
      const takeSteers = (task: TaskId, run?: RunId) =>
        Effect.gen(function* () {
          const rows = yield* steers(task, run)
          for (const row of rows) yield* sql`DELETE FROM task_steers WHERE id = ${row.id}`.pipe(Effect.orDie)
          return rows
        })

      const lostBackground = (task: TaskId) =>
        Effect.map(lostRows(sql`SELECT lost_background AS lost FROM tasks WHERE id = ${task}`), (rows) => rows[0]?.lost ?? [])
      const setLostBackground = (task: TaskId, lost: ReadonlyArray<LostBackground>) =>
        Effect.gen(function* () {
          const text = lost.length === 0 ? null : yield* encodeJson(lost.slice(-10))
          yield* sql`UPDATE tasks SET lost_background = ${text} WHERE id = ${task}`.pipe(Effect.orDie)
        })

      return TaskRepo.of({
        lostBackground,
        setLostBackground,
        queued,
        enqueue,
        takeQueued,
        queueAhead,
        steers,
        addSteer,
        steerWritten: (id) => sql`UPDATE task_steers SET written = 1 WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
        takeSteer,
        takeSteers,
        get: (id) => first(byId(id)),
        exists: (id) => Effect.map(count(sql`SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ${id}) AS n`), (n) => n === 1),
        inSet: set,
        heldBy: (task) => first(heldByLead(task)),
        getMany: (ids) => (ids.length === 0 ? Effect.succeed([]) : byIds(ids)),
        all: everything(undefined),
        unstackedPrProjects: Effect.map(
          projectIdRows(sql`SELECT DISTINCT t.project_id AS id FROM tasks t WHERE t.project_id IS NOT NULL AND t.kind = 'task'
            AND t.status != 'done' AND t.github_stack IS NULL AND t.pr_url IS NOT NULL ORDER BY t.project_id`),
          (rows) => rows.map((r) => r.id),
        ),
        worktreesInFlux: inFluxRows(
          sql`SELECT t.id, t.worktree_state, t.worktree_path FROM tasks t
            WHERE t.worktree_state IN ('setting_up', 'tearing_down') AND ${sql.literal(IN_ALL)} ${sql.literal(ALL_ORDER)}`,
        ),
        restacksDue: Effect.map(
          taskIdRows(
            sql`SELECT t.id FROM tasks t WHERE t.kind = 'task' AND t.restack = 'due' AND t.status != 'done' AND ${sql.literal(IN_ALL)} ${sql.literal(ALL_ORDER)}`,
          ),
          (rows) => rows.map((r) => r.id),
        ),
        states: stateRows(
          sql`SELECT t.id, t.kind, t.status, t.running, t.review, t.attention_reason FROM tasks t WHERE ${sql.literal(IN_ALL)} ${sql.literal(ALL_ORDER)}`,
        ),
        list,
        projectTasks: (id) => ofProject({ project: id, kind: "task" }),
        reviewThreads: (id) => reviews(id),
        byNumber: (id, n) => first(numbered({ project: id, n })),
        projectlessByNumber: (profileId, family, n) => first(projectlessNumbered({ profile: profileId, family, n })),
        insert,
        write,
        delete: remove,
        endPosition,
        finishedLast: (id) =>
          Effect.map(
            idRows(sql`SELECT t.id AS id FROM tasks t WHERE t.project_id = ${id} AND t.kind = 'task'
              AND (SELECT r.finished FROM runs r WHERE r.task_id = t.id ORDER BY r.seq DESC LIMIT 1) = 1`),
            (rows) => new Set(rows.map((r) => r.id)),
          ),
        project,
        projects,
        profile,
        profiles,
        configs,
        groupProjects,
        learningBuildModel,
        learningProjects,
      })
    }),
  )
}
