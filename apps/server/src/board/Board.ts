import { Context, Effect, Layer, Stream } from "effect"
import { compactTask, diffTask } from "@huntaway/contracts"
import type { BoardEvent, BoardMessage, BoardSnapshot, CompactBoardSnapshot, Project, ProjectId, Task, TaskId } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import type { Since } from "../platform/Events.ts"
import { Identity } from "../platform/Identity.ts"
import { Permissions } from "../permissions/Permissions.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Usage } from "../profiles/Usage.ts"
import { Projects } from "../projects/Projects.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { PenRepo } from "../tasks/PenRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"

/** Options for `Board.watch` wire reduction (HE-159). */
export interface WatchOptions {
  /** Send a `CompactBoardSnapshot` (pruned archived-project/idle-review tasks, slimmed done tasks, omitted defaults). */
  readonly compact?: boolean | undefined
  /** Send `task_patch` field-level deltas for subsequent updates to tasks already sent on this stream. */
  readonly deltas?: boolean | undefined
}

export interface BoardShape {
  /** Everything the board holds for this host, read in one transaction, as at `seq`. */
  readonly snapshot: (seq: number) => Effect.Effect<BoardSnapshot>
  /**
   * `board.watch` (docs/plan/05-protocol.md, The board): `hello`, then the events after `since` when this boot can
   * replay them, else a snapshot; then every event. Ends with `resync` if the subscriber falls too far behind. `"events"`
   * (`events_only`): `hello` and then only the events after it.
   */
  readonly watch: (since: Since | "events" | undefined, options?: WatchOptions) => Stream.Stream<BoardMessage>
}

/**
 * Prepares the task list of a compact snapshot (pure): drops archived projects' tasks and non-running `kind === "review"`
 * threads, and trims heavy `review`/`summaries` fields on `status === "done"` tasks (marking them `detail_omitted: true`
 * so the task view hydrates them lazily via `tasks.get` if opened).
 */
export const slimSnapshotTasks = (tasks: ReadonlyArray<Task>, archivedProjectIds: ReadonlySet<ProjectId>): ReadonlyArray<Task> => {
  const out: Array<Task> = []
  for (const t of tasks) {
    if (t.project_id !== null && archivedProjectIds.has(t.project_id)) continue
    if (t.kind === "review" && !t.running) continue
    const hasRunningReview = t.review?.state === "running" || t.summaries.some((s) => s.state === "running")
    if (t.status === "done" && !hasRunningReview && (t.review !== null || t.summaries.length > 0)) {
      out.push(Object.assign({}, t, { review: null, summaries: [], detail_omitted: true }))
    } else {
      out.push(t)
    }
  }
  return out
}

/** The board's subscription. It reads every area, so its area (`board/`) sits below them all, above `lifecycle/` (a read-only server serves it without the reactor). */
export class Board extends Context.Service<Board, BoardShape>()("huntaway-server/board/Board") {
  static readonly layer = Layer.effect(
    Board,
    Effect.gen(function* () {
      const db = yield* Db
      const events = yield* Events
      const identity = yield* Identity
      const profiles = yield* Profiles
      const configs = yield* AgentConfigs
      const projects = yield* Projects
      const settings = yield* HostSettings
      const tasks = yield* TaskRepo
      const pens = yield* PenRepo
      const usage = yield* Usage
      const permissions = yield* Permissions

      const snapshot = Effect.fn("Board.snapshot")(function* (seq: number) {
        return yield* db.tx(
          Effect.gen(function* () {
            const allProfiles = yield* profiles.list
            const active: Array<Project> = []
            const archived: Array<Project> = []
            for (const profile of allProfiles) {
              active.push(...(yield* projects.list(profile.id, false).pipe(Effect.orDie)))
              archived.push(...(yield* projects.list(profile.id, true).pipe(Effect.orDie)))
            }
            const snap: BoardSnapshot = {
              type: "snapshot",
              seq,
              profiles: allProfiles,
              configs: yield* configs.list,
              projects: active,
              archived_projects: archived,
              tasks: yield* tasks.all,
              pens: yield* pens.all,
              settings: yield* settings.get,
              usage: yield* usage.snapshot,
              approvals: yield* permissions.approvals,
            }
            return snap
          }),
        )
      })

      const archivedIdsNow = Effect.gen(function* () {
        const allProfiles = yield* profiles.list
        const ids = new Set<ProjectId>()
        for (const profile of allProfiles) {
          const archived = yield* projects.list(profile.id, true).pipe(Effect.orDie)
          for (const p of archived) ids.add(p.id)
        }
        return ids
      })

      const watch = (since: Since | "events" | undefined, options?: WatchOptions): Stream.Stream<BoardMessage> =>
        Stream.unwrap(
          Effect.gen(function* () {
            const compact = options?.compact === true
            const deltas = options?.deltas === true
            const watching = yield* events.watch(since === "events" ? undefined : since)
            const hello: BoardMessage = { type: "hello", host_id: identity.hostId, boot: events.boot, seq: watching.seq }

            const seen = new Map<TaskId, Task>()
            const archivedIds = new Set<ProjectId>()
            let first: ReadonlyArray<BoardMessage>
            let replay: ReadonlyArray<BoardEvent> = []

            if (since === "events") {
              first = []
            } else if (watching.replay !== null) {
              first = []
              replay = watching.replay
              if (compact) {
                for (const id of yield* archivedIdsNow) archivedIds.add(id)
                // On a compact replay, we do not know which projects were archived when the client took its earlier
                // compact snapshot (omitting their tasks). Treat any project appearing as unarchived in the replay as
                // possibly previously archived so `transformEvent` yields `resync` and the client reloads its tasks.
                for (const e of replay) {
                  if (e.type === "project" && e.project.archived_at === null) archivedIds.add(e.project.id)
                }
              }
            } else {
              const snap = yield* snapshot(watching.seq)
              for (const p of snap.archived_projects) archivedIds.add(p.id)
              if (compact) {
                const slimmed = slimSnapshotTasks(snap.tasks, archivedIds)
                if (deltas) for (const t of slimmed) seen.set(t.id, t)
                const compactSnap: CompactBoardSnapshot = {
                  type: "snapshot",
                  compact: true,
                  seq: snap.seq,
                  profiles: snap.profiles,
                  configs: snap.configs,
                  projects: snap.projects,
                  archived_projects: snap.archived_projects,
                  tasks: slimmed.map(compactTask),
                  pens: snap.pens,
                  settings: snap.settings,
                  usage: snap.usage,
                  approvals: snap.approvals,
                }
                first = [compactSnap]
              } else {
                if (deltas) for (const t of snap.tasks) seen.set(t.id, t)
                first = [snap]
              }
            }

            if (!compact && !deltas) {
              return Stream.concat(Stream.fromIterable([hello, ...first, ...replay]), watching.live)
            }

            const transformEvent = (event: BoardEvent): BoardMessage | null => {
              if (event.type === "task") {
                if (compact && event.task.project_id !== null && archivedIds.has(event.task.project_id)) return null
                if (deltas) {
                  const prev = seen.get(event.task.id)
                  seen.set(event.task.id, event.task)
                  if (prev !== undefined) {
                    const patch = diffTask(prev, event.task)
                    return { type: "task_patch", id: event.task.id, patch: patch ?? {}, seq: event.seq }
                  }
                }
                return event
              }
              if (event.type === "task_deleted") {
                seen.delete(event.id)
                return event
              }
              if (event.type === "project_deleted") {
                archivedIds.delete(event.id)
                for (const [id, t] of seen) if (t.project_id === event.id) seen.delete(id)
                return event
              }
              if (event.type === "project" && compact) {
                if (event.project.archived_at !== null) {
                  archivedIds.add(event.project.id)
                  return event
                }
                if (archivedIds.has(event.project.id)) {
                  // A project whose tasks were omitted from the compact snapshot was just unarchived: ask the client to
                  // resync so it receives that project's tasks cleanly.
                  archivedIds.delete(event.project.id)
                  return { type: "resync", seq: event.seq }
                }
              }
              return event
            }

            const eventsStream = Stream.concat(Stream.fromIterable(replay), watching.live).pipe(
              Stream.map(transformEvent),
              Stream.filter((m): m is BoardMessage => m !== null),
              Stream.takeUntil((m) => m.type === "resync"),
            )
            return Stream.concat(Stream.fromIterable([hello, ...first]), eventsStream)
          }),
        )

      return Board.of({ snapshot, watch })
    }),
  )
}
