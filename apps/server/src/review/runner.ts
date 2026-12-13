import { Effect, Option } from "effect"
import { SecureRandom } from "effect/crypto"
import { RunId, TaskId } from "@huntaway/contracts"
import type { AgentConfigId, Project, Task } from "@huntaway/contracts"
import { ContextMeter } from "../agents/ContextMeter.ts"
import { Git } from "../git/Git.ts"
import { TaskBase } from "../git/TaskBase.ts"
import { Actor, Changes } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { LaunchFacts } from "../runs/LaunchFacts.ts"
import type { Run } from "../runs/Run.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Runs } from "../runs/Runs.ts"
import { deriveColumns } from "../tasks/decide.ts"
import type { TaskColumns } from "../tasks/decide.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { failureText, ReviewRefused } from "./model.ts"
import { ReviewRepo } from "./ReviewRepo.ts"
import { readWork, revParse } from "./work.ts"

const skip = (verb: string, manual: boolean, why: string) => (manual ? Effect.fail(ReviewRefused.conflict(`Can't ${verb}: ${why}`)) : Effect.succeed(null))

export const makeReviewRunner = Effect.gen(function* () {
  const db = yield* Db
  const locks = yield* KeyedLock
  const tasks = yield* TaskRepo
  const projects = yield* ProjectRepo
  const profiles = yield* ProfileRepo
  const configs = yield* AgentConfigRepo
  const facts = yield* LaunchFacts
  const git = yield* Git
  const taskBase = yield* TaskBase
  const runs = yield* Runs
  const runRepo = yield* RunRepo
  const threads = yield* Threads
  const readers = yield* ThreadReaders
  const meter = yield* ContextMeter
  const repo = yield* ReviewRepo
  const config = yield* ServerConfig
  const random = yield* SecureRandom.SecureRandom
  const events = yield* Events
  const changes = yield* Changes

  const changeTaskWith = <A, E>(
    id: TaskId,
    decide: (task: Task) => Effect.Effect<readonly [TaskColumns, A] | null, E>,
  ): Effect.Effect<{ readonly after: Task; readonly value: A } | null, E> =>
    locks
      .withLock(["task", id])(
        db.tx(
          Effect.gen(function* () {
            const before = yield* tasks.get(id)
            if (before === null) return null
            const decided = yield* decide(before)
            if (decided === null) return null
            const [columns, value] = decided
            const at = yield* nowTimestamp
            yield* tasks.write(id, deriveColumns(before, columns, at), at)
            const after = yield* tasks.get(id)
            if (after === null) return null
            yield* events.emit({ type: "task", task: after })
            return { before, after, value }
          }),
        ),
      )
      .pipe(
        Effect.tap((done) =>
          done === null ? Effect.void : changes.offer({ _tag: "TaskChanged", before: done.before, after: done.after, cause: Actor.board }),
        ),
        Effect.map((done) => (done === null ? null : { after: done.after, value: done.value })),
      )

  const changeTask = <E>(id: TaskId, decide: (task: Task) => Effect.Effect<TaskColumns | null, E>): Effect.Effect<Task | null, E> =>
    changeTaskWith(id, (task) => Effect.map(decide(task), (columns) => (columns === null ? null : ([columns, undefined] as const)))).pipe(
      Effect.map((done) => done?.after ?? null),
    )

  const writeTask = (id: TaskId, columns: TaskColumns) => changeTask(id, () => Effect.succeed(columns))

  const notice = (id: TaskId, level: "info" | "warning" | "error", text: string, detail?: string | null) =>
    threads.notice(id, level, text, detail ?? undefined).pipe(Effect.ignore)

  const preflight = Effect.fnUntraced(function* (
    id: TaskId,
    manual: boolean,
    opts: {
      readonly verb: string
      readonly noProject: string
      readonly agentWorking: string
      readonly noWorktree: string
      readonly alreadyRunning: string
      readonly skipAuto: (task: Task, project: Project) => boolean
      readonly isRunning: (task: Task) => boolean
    },
  ) {
    const task = yield* tasks.get(id)
    if (task === null) return yield* new TaskNotFound({ id })
    const project = task.project_id !== null && task.kind === "task" ? Option.getOrNull(yield* projects.get(task.project_id)) : null
    if (project === null) return yield* skip(opts.verb, manual, opts.noProject)
    if (!manual && opts.skipAuto(task, project)) return null
    const lastRun = yield* repo.latestRun(task.id)
    if (yield* runs.isRunning(task.id)) return yield* skip(opts.verb, manual, opts.agentWorking)
    if (config.noAgents) return yield* skip(opts.verb, manual, "this host can't run agents")
    const dir = task.worktree_state === "ready" ? task.worktree_path : null
    const branch = task.branch
    if (dir === null || branch === null) return yield* skip(opts.verb, manual, opts.noWorktree)
    if (opts.isRunning(task)) return yield* skip(opts.verb, manual, opts.alreadyRunning)
    const head = yield* revParse(git, dir, "HEAD")
    if (head === null) return yield* ReviewRefused.invalid("couldn't read the worktree's HEAD commit")
    const work = yield* readWork(git, taskBase, dir, task, project, head)
    return { task, project, lastRun, dir, branch, head, work }
  })

  const createThread = Effect.fnUntraced(function* (
    task: Task,
    project: Project,
    spec: {
      readonly task_type: "summary" | null
      readonly title: string
      readonly description: string
      readonly model: string | null
      readonly effort: string | null
      readonly claude_config_id: AgentConfigId | null
    },
  ) {
    const threadId = TaskId.make(yield* random.uuidV4())
    yield* repo.insertThread(threadId, { profile_id: task.profile_id, project_id: project.id, parent_id: task.id, ...spec }, yield* nowTimestamp)
    const thread = yield* tasks.get(threadId)
    if (thread === null) return yield* new TaskNotFound({ id: threadId })
    yield* events.emit({ type: "task", task: thread })
    return thread
  })

  const prepareThread = Effect.fnUntraced(function* (thread: Task, busyLabel: string, kind: string, skills: ReadonlyArray<string>) {
    if (yield* runs.isRunning(thread.id)) {
      return yield* ReviewRefused.conflict(`the ${kind} thread's agent (${busyLabel}) is busy; wait for it to finish or stop it`)
    }
    const afterRun = (yield* repo.latestRun(thread.id)) ?? RunId.make("")
    yield* repo.setSkills(thread.id, skills)
    return afterRun
  })

  const resetThread = Effect.fnUntraced(function* (threadId: TaskId) {
    yield* writeTask(threadId, { session_id: null })
    yield* meter.clear(threadId)
  })

  const recordIfIdle = (taskId: TaskId, lastRun: RunId | null, columns: TaskColumns) =>
    changeTask(taskId, () =>
      Effect.gen(function* () {
        if ((yield* repo.laterRun(taskId, lastRun)) || (yield* runs.isRunning(taskId))) return null
        return columns
      }),
    )

  const stopThreads = Effect.fnUntraced(function* (
    id: TaskId,
    decideStop: (
      task: Task,
      at: Awaited<typeof nowTimestamp extends Effect.Effect<infer A> ? A : never>,
    ) => readonly [TaskColumns, ReadonlyArray<TaskId>] | null,
  ) {
    const stopped = yield* changeTaskWith(id, (task) => Effect.map(nowTimestamp, (at) => decideStop(task, at)))
    const running = stopped?.value ?? []
    for (const thread of running) yield* runs.stop(thread)
    return running.length > 0
  })

  const recoverParts = Effect.fnUntraced(function* <P extends { readonly thread_id: TaskId; readonly after_run?: RunId | undefined }>(
    parts: ReadonlyArray<P>,
    onRun: (part: P, row: Run) => Effect.Effect<void>,
    onMissing: (part: P) => Effect.Effect<void>,
  ) {
    for (const part of parts) {
      if (yield* runs.isRunning(part.thread_id)) continue
      const latest = yield* repo.latestRun(part.thread_id)
      const ran = latest !== null && (yield* repo.runAfter(part.thread_id, latest, part.after_run))
      const row = ran && latest !== null ? Option.getOrNull(yield* runRepo.get(latest)) : null
      if (row !== null) yield* onRun(part, row)
      else yield* onMissing(part)
    }
  })

  const guarded = <A, E>(id: TaskId, logVerb: string, noticeTitle: string, effect: Effect.Effect<A, E>) =>
    effect.pipe(
      Effect.asVoid,
      Effect.catchCause((cause) =>
        Effect.gen(function* () {
          const why = failureText(cause)
          yield* Effect.logWarning(`task=${id} couldn't start ${logVerb}: ${why}`)
          yield* notice(id, "warning", noticeTitle, why)
        }),
      ),
    )

  return {
    locks,
    tasks,
    projects,
    profiles,
    configs,
    facts,
    git,
    runs,
    readers,
    repo,
    changeTaskWith,
    changeTask,
    writeTask,
    notice,
    skip,
    preflight,
    createThread,
    prepareThread,
    resetThread,
    recordIfIdle,
    stopThreads,
    recoverParts,
    guarded,
  }
})
