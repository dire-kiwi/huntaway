import { assert, layer } from "@effect/vitest"
import { Effect, Fiber, Stream } from "effect"
import { expandTask, TaskId, Timestamp } from "@huntaway/contracts"
import type { BoardMessage } from "@huntaway/contracts"
import { TestBoard, tempDir } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Board } from "./Board.ts"
import { Reactor } from "../lifecycle/Reactor.ts"

const kinds = (messages: ReadonlyArray<BoardMessage>) => messages.map((m) => (m.type === "task" ? `task:${m.task.title}` : m.type))

layer(TestBoard())("Board", (it) => {
  it.effect("hello, a snapshot of the board, then every change; a resume replays only what came after", () =>
    Effect.gen(function* () {
      const board = yield* Board
      const profiles = yield* Profiles
      const projects = yield* Projects
      const tasks = yield* Tasks
      const profile = yield* profiles.create({ name: "me" })
      const project = yield* projects.create({ profile_id: profile.id, repo_path: yield* tempDir, name: "Web" })
      const first = yield* tasks.create({ project_id: project.id, title: "First" }, Actor.user)

      // A fresh subscription: hello, then a snapshot with what is there.
      const opened = yield* board.watch(undefined).pipe(Stream.take(4), Stream.runCollect, Effect.forkChild)
      yield* Effect.yieldNow
      const [hello, snapshot] = yield* board.watch(undefined).pipe(Stream.take(2), Stream.runCollect)
      assert.strictEqual(hello?.type, "hello")
      assert.strictEqual(snapshot?.type, "snapshot")
      if (snapshot?.type !== "snapshot" || hello?.type !== "hello") return
      assert.deepStrictEqual(
        snapshot.tasks.map((t) => t.key),
        ["WEB-1"],
      )
      assert.deepStrictEqual(
        snapshot.profiles.map((p) => p.name),
        ["me"],
      )
      assert.deepStrictEqual(
        snapshot.projects.map((p) => p.name),
        ["Web"],
      )

      // Changes after it arrive as events, in order.
      yield* tasks.create({ project_id: project.id, title: "Second" }, Actor.user)
      yield* tasks.update(first.id, { status: "in_progress" }, Actor.user)
      assert.deepStrictEqual(kinds(yield* Fiber.join(opened)), ["hello", "snapshot", "task:Second", "task:First"])

      // A resume from the snapshot's seq gets only the two events, no snapshot.
      const resumed = yield* board.watch({ boot: hello.boot, seq: snapshot.seq }).pipe(Stream.take(3), Stream.runCollect)
      assert.deepStrictEqual(kinds(resumed), ["hello", "task:Second", "task:First"])
      // A resume from another boot gets a snapshot.
      const other = yield* board.watch({ boot: "earlier", seq: snapshot.seq }).pipe(Stream.take(2), Stream.runCollect)
      assert.deepStrictEqual(kinds(other), ["hello", "snapshot"])

      // Events only (settings sync's watch of a peer): hello, then the next change, with no snapshot and no replay.
      const live = yield* board.watch("events").pipe(Stream.take(2), Stream.runCollect, Effect.forkChild)
      yield* Effect.yieldNow
      yield* tasks.create({ project_id: project.id, title: "Third" }, Actor.user)
      assert.deepStrictEqual(kinds(yield* Fiber.join(live)), ["hello", "task:Third"])
      yield* (yield* Reactor).idle
    }),
  )

  it.effect("compact + deltas omits archived-project tasks, slims done tasks, sends task_patch deltas, and resyncs on unarchive (HE-159)", () =>
    Effect.gen(function* () {
      const board = yield* Board
      const profiles = yield* Profiles
      const projects = yield* Projects
      const tasks = yield* Tasks
      const taskRepo = yield* TaskRepo
      const profile = yield* profiles.create({ name: "wire" })
      const activeProj = yield* projects.create({ profile_id: profile.id, repo_path: yield* tempDir, name: "Active" })
      const archivedProj = yield* projects.create({ profile_id: profile.id, repo_path: yield* tempDir, name: "Archived" })

      const todo = yield* tasks.create({ project_id: activeProj.id, title: "Todo task", description: "Long spec text" }, Actor.user)
      const done = yield* tasks.create({ project_id: activeProj.id, title: "Done task", status: "done", resolution: "done" }, Actor.user)
      const now = Timestamp.make("2026-11-12T00:00:00.000Z")
      // Populate heavy review + summary on the done task to verify compact snapshot slims them.
      yield* taskRepo.write(
        done.id,
        {
          review: {
            thread_id: TaskId.make("rev-done"),
            state: "passed",
            head: "abc",
            summary: "Big review summary",
            issues: [],
            fixes: 0,
            extra_rounds: 0,
            updated_at: now,
            reviewers: [],
          },
          summaries: [{ thread_id: TaskId.make("sum-done"), label: "Haiku", state: "done", head: "abc", text: "Big change summary", updated_at: now }],
        },
        now,
      )
      yield* tasks.create({ project_id: archivedProj.id, title: "Hidden in archive" }, Actor.user)
      yield* projects.update(archivedProj.id, { archived: true })

      // Subscribe with compact + deltas: snapshot omits archived project's task and slims done task.
      const stream = yield* board.watch(undefined, { compact: true, deltas: true }).pipe(Stream.take(5), Stream.runCollect, Effect.forkChild)
      yield* Effect.yieldNow

      // Update an existing task -> arrives as a compact `task_patch` containing only changed fields (not description).
      yield* tasks.update(todo.id, { starred: true }, Actor.user)
      // Create a brand new task -> arrives as a full `task` event (not yet seen on this stream).
      yield* tasks.create({ project_id: activeProj.id, title: "Brand new" }, Actor.user)
      // Unarchiving a project emits `resync` so the compact subscriber reloads its tasks.
      yield* projects.update(archivedProj.id, { archived: false })

      const got = yield* Fiber.join(stream)
      assert.strictEqual(got[0]?.type, "hello")
      const snap = got[1]
      assert.strictEqual(snap?.type, "snapshot")
      if (snap?.type !== "snapshot" || !("compact" in snap)) return
      assert.strictEqual(snap.compact, true)
      const titles = snap.tasks.map((t) => t.title)
      assert.include(titles, "Todo task")
      assert.include(titles, "Done task")
      assert.notInclude(titles, "Hidden in archive")
      const compactDone = snap.tasks.find((t) => t.id === done.id)
      assert.isDefined(compactDone)
      if (compactDone !== undefined) {
        const expanded = expandTask(compactDone)
        assert.isTrue(expanded.detail_omitted)
        assert.isNull(expanded.review)
        assert.deepStrictEqual(expanded.summaries, [])
      }

      const patchMsg = got[2]
      assert.strictEqual(patchMsg?.type, "task_patch")
      if (patchMsg?.type === "task_patch") {
        assert.strictEqual(patchMsg.id, todo.id)
        assert.strictEqual(patchMsg.patch.starred, true)
        assert.isUndefined(patchMsg.patch.description)
      }

      assert.strictEqual(got[3]?.type, "task")
      assert.strictEqual(got[4]?.type, "resync")
      yield* (yield* Reactor).idle
    }),
  )

  it.effect("compact resume across project unarchive emits resync so omitted tasks are reloaded (HE-159)", () =>
    Effect.gen(function* () {
      const board = yield* Board
      const profiles = yield* Profiles
      const projects = yield* Projects
      const tasks = yield* Tasks
      const profile = yield* profiles.create({ name: "resume-unarchive" })
      const active = yield* projects.create({ profile_id: profile.id, repo_path: yield* tempDir, name: "Active" })
      const archived = yield* projects.create({ profile_id: profile.id, repo_path: yield* tempDir, name: "Archived" })
      const hidden = yield* tasks.create({ project_id: archived.id, title: "Hidden while archived" }, Actor.user)
      const visible = yield* tasks.create({ project_id: active.id, title: "Visible task" }, Actor.user)
      yield* projects.update(archived.id, { archived: true })

      // Initial compact snapshot omits the archived project's task, then the stream drops.
      const [hello, snap] = yield* board.watch(undefined, { compact: true, deltas: true }).pipe(Stream.take(2), Stream.runCollect)
      assert.strictEqual(hello?.type, "hello")
      assert.strictEqual(snap?.type, "snapshot")
      if (hello?.type !== "hello" || snap?.type !== "snapshot") return
      assert.notInclude(
        snap.tasks.map((t) => t.id),
        hidden.id,
      )

      // While disconnected, a task in the active project changes (normal compact replay still works without resync).
      yield* tasks.update(visible.id, { starred: true }, Actor.user)
      const normalResume = yield* board.watch({ boot: hello.boot, seq: snap.seq }, { compact: true, deltas: true }).pipe(Stream.take(2), Stream.runCollect)
      assert.strictEqual(normalResume[0]?.type, "hello")
      assert.strictEqual(normalResume[1]?.type, "task")

      // While disconnected again, the previously archived project is unarchived.
      yield* projects.update(archived.id, { archived: false })

      // Resuming with compact=true across that unarchive must end the stream with `resync`.
      const resumed = yield* board.watch({ boot: hello.boot, seq: snap.seq }, { compact: true, deltas: true }).pipe(Stream.runCollect)
      assert.strictEqual(resumed[0]?.type, "hello")
      assert.strictEqual(resumed.at(-1)?.type, "resync")
      yield* (yield* Reactor).idle
    }),
  )
})
