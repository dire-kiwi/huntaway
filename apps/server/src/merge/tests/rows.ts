import { Cause, Effect, Exit, FileSystem, Layer } from "effect"
import type { Scope } from "effect"
import { SqlClient } from "effect/sql"
import { ProfileId, ProjectId, TaskId, Timestamp } from "@huntaway/contracts"
import type { Project, Task } from "@huntaway/contracts"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import { Checkpoints } from "../../git/Checkpoints.ts"
import { Restack } from "../../git/Restack.ts"
import { Reactor } from "../../lifecycle/Reactor.ts"
import { Actor } from "../../platform/Changes.ts"
import type { ServerConfigShape } from "../../platform/ServerConfig.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { Projects } from "../../projects/Projects.ts"
import { Runs } from "../../runs/Runs.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { ThreadReaders } from "../../threads/ThreadReaders.ts"
import { Threads } from "../../threads/Threads.ts"

const AT = Timestamp.make("2026-11-01T10:00:00.000Z")
const D1 = { profile_id: ProfileId.make("p"), project_id: ProjectId.make("pr"), kind: "task" as const, parent_id: null, task_type: null, labels: [] }
const D2 = { group_name: null, pen_id: null, fanout_id: null, created_by: null, work_dir: null, title_pinned: false, description: "" }
const D3 = { status: "in_review" as const, resolution: null, done_at: null, attention_reason: null, starred: false, remind_at: null, reminder: null }
const D4 = { preview_url: null, pr_url: null, pr_checks: null, external_links: [], todos: [], tracked: [], context: null, document_at: null, cost_usd: 0 }
const D5 = { last_activity_at: AT, created_at: AT, updated_at: AT, use_worktree: true, worktree_path: null, worktree_state: "ready" as const }
const D6 = { worktree_error: null, base_branch: "main", start_from: null, merges_into: null, carries: null, restack: null, github_stack: null }
const D7 = { stack_title: null, stack_description: null, stack_pinned: false, stack_run: null, merging: false, remerge: false, merge_approval: null }
const D8 = { depends_on: [], waiting: false, session_id: null, running: false, run_started_at: null, steerable: false, limit_reset_at: null }
const D9 = { agent_wait: null, background_work: null, servers: [], queued_message: null, steering: [], model: null, effort: null, permission_mode: null }
const D0 = { claude_config_id: null, auto_allow: [], review: null, summaries: [], rewind: null }

export const task = (id: string, over: Partial<Task> = {}): Task => {
  const n = id.charCodeAt(0) - 96
  return Object.assign(
    {},
    D1,
    D2,
    D3,
    D4,
    D5,
    D6,
    D7,
    D8,
    D9,
    D0,
    { id: TaskId.make(id), number: n, key: `X-${id}`, position: n, title: id.toUpperCase(), branch: `ia/x-${id}` },
    over,
  )
}

export type BoardR = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope

export const board = <A, E>(effect: Effect.Effect<A, E, BoardR>, config: Partial<ServerConfigShape> = {}) =>
  Effect.scoped(Effect.flatMap(Layer.build(TestBoard(config)), (services) => Effect.provideContext(Effect.scoped(effect), services)))

export const initProject = (opts: { name?: string; key?: string; withRemote?: boolean; profileId?: Project["profile_id"] } = {}) =>
  Effect.gen(function* () {
    const top = yield* tempDir
    const [repo, remote] = [`${top}/repo`, `${top}/remote.git`]
    yield* (yield* FileSystem.FileSystem).makeDirectory(repo, { recursive: true }).pipe(Effect.orDie)
    yield* git(repo, ["init", "-q", "-b", "master"])
    yield* git(repo, ["commit", "-q", "--allow-empty", "-m", "init"])
    if (opts.withRemote) {
      yield* git(top, ["init", "-q", "--bare", "-b", "master", remote])
      yield* git(repo, ["remote", "add", "origin", remote])
      yield* git(repo, ["push", "-q", "-u", "origin", "master"])
    }
    const name = opts.name ?? "x"
    const profile = opts.profileId ?? (yield* (yield* Profiles).create({ name: `p-${name}` }).pipe(Effect.orDie)).id
    const project = yield* (yield* Projects)
      .create({ profile_id: profile, name, ...(opts.key === undefined ? {} : { key: opts.key }), repo_path: repo, base_branch: "master" })
      .pipe(Effect.orDie)
    return { project, repo, remote }
  })

export const settle = (restackIds: ReadonlyArray<TaskId> = [], rounds = 4) =>
  Effect.gen(function* () {
    const [sql, runs, reactor, checkpoints, restack] = [yield* SqlClient.SqlClient, yield* Runs, yield* Reactor, yield* Checkpoints, yield* Restack]
    for (let i = 0; i < rounds; i++) {
      yield* reactor.idle
      for (const id of restackIds) yield* restack.settled(id)
      for (const { id } of yield* sql<{ readonly id: TaskId }>`SELECT id FROM tasks`.pipe(Effect.orDie)) {
        yield* runs.launched(id)
        yield* checkpoints.settled(id)
      }
      yield* reactor.idle
    }
  })

export const updateTask = (id: TaskId, patch: Parameters<Tasks["Service"]["update"]>[1], by = Actor.user) =>
  Effect.flatMap(Tasks, (tasks) => tasks.update(id, patch, by))

export const moveTask = (id: TaskId, status: Task["status"], resolution?: Task["resolution"]) =>
  Effect.andThen(updateTask(id, { status, ...(resolution === undefined ? {} : { resolution }) }).pipe(Effect.orDie), settle())

export const lastPrompt = (id: TaskId) =>
  Effect.map(
    Effect.flatMap(ThreadReaders, (r) => r.lastUserMessage(id)),
    (m) => m?.text ?? "",
  )

export const notices = (id: TaskId) =>
  Effect.map(Effect.flatMap(Threads, (t) => t.stored(id)).pipe(Effect.orDie), (s) => s.entries.flatMap((e) => (e.item.type === "notice" ? [e.item.text] : [])))

export const failure = (exit: Exit.Exit<unknown, unknown>): string => {
  if (Exit.isSuccess(exit)) return ""
  const e = Cause.squash(exit.cause)
  if (typeof e === "object" && e !== null && "detail" in e && typeof e.detail === "string") return e.detail
  if (typeof e === "object" && e !== null && "reason" in e && typeof e.reason === "string") return e.reason
  return String(e)
}
