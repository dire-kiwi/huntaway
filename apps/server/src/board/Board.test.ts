import { assert, layer } from "@effect/vitest"
import { Effect, Fiber, Stream } from "effect"
import { expandTask, TaskId, Timestamp, type BoardMessage } from "@huntaway/contracts"
import { TestBoard, tempDir } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Board } from "./Board.ts"
import { Reactor } from "../lifecycle/Reactor.ts"

const kinds = (messages: ReadonlyArray<BoardMessage>) => messages.map((m) => (m.type === "task" ? `task:${m.task.title}` : m.type))
const COMPACT = { compact: true, deltas: true } as const
const makeProject = (profileName: string, name: string) =>
  Effect.gen(function* () {
    const profile = yield* (yield* Profiles).create({ name: profileName })
    return { profile, project: yield* (yield* Projects).create({ profile_id: profile.id, repo_path: yield* tempDir, name }) }
  })
const take = (since: Parameters<(typeof Board.Service)["watch"]>[0], n: number, opts?: Parameters<(typeof Board.Service)["watch"]>[1]) =>
  Effect.flatMap(Board, (b) => b.watch(since, opts).pipe(Stream.take(n), Stream.runCollect))

layer(TestBoard())("Board", (it) => {
  it.effect("hello, snapshot, live changes, resume replay, and events-only watch", () =>
    Effect.gen(function* () {
      const tasks = yield* Tasks
      const { project } = yield* makeProject("me", "Web")
      const first = yield* tasks.create({ project_id: project.id, title: "First" }, Actor.user)
      const opened = yield* take(undefined, 4).pipe(Effect.forkChild)
      yield* Effect.yieldNow
      const [hello, snapshot] = yield* take(undefined, 2)
      if (snapshot?.type !== "snapshot" || hello?.type !== "hello") assert.fail("expected hello + snapshot")
      assert.deepStrictEqual(
        [snapshot.tasks.map((t) => t.key), snapshot.profiles.map((p) => p.name), snapshot.projects.map((p) => p.name)],
        [["WEB-1"], ["me"], ["Web"]],
      )
      yield* tasks.create({ project_id: project.id, title: "Second" }, Actor.user)
      yield* tasks.update(first.id, { status: "in_progress" }, Actor.user)
      assert.deepStrictEqual(kinds(yield* Fiber.join(opened)), ["hello", "snapshot", "task:Second", "task:First"])
      assert.deepStrictEqual(kinds(yield* take({ boot: hello.boot, seq: snapshot.seq }, 3)), ["hello", "task:Second", "task:First"])
      assert.deepStrictEqual(kinds(yield* take({ boot: "earlier", seq: snapshot.seq }, 2)), ["hello", "snapshot"])
      const live = yield* take("events", 2).pipe(Effect.forkChild)
      yield* Effect.yieldNow
      yield* tasks.create({ project_id: project.id, title: "Third" }, Actor.user)
      assert.deepStrictEqual(kinds(yield* Fiber.join(live)), ["hello", "task:Third"])
      yield* (yield* Reactor).idle
    }),
  )

  it.effect("compact + deltas omits archived tasks, slims done tasks, patches updates, and resyncs on unarchive (HE-159)", () =>
    Effect.gen(function* () {
      const [board, projects, tasks] = [yield* Board, yield* Projects, yield* Tasks]
      const { profile, project: activeProj } = yield* makeProject("wire", "Active")
      const archivedProj = yield* projects.create({ profile_id: profile.id, repo_path: yield* tempDir, name: "Archived" })
      const todo = yield* tasks.create({ project_id: activeProj.id, title: "Todo task", description: "Long spec text" }, Actor.user)
      const done = yield* tasks.create({ project_id: activeProj.id, title: "Done task", status: "done", resolution: "done" }, Actor.user)
      const now = Timestamp.make("2026-11-12T00:00:00.000Z")
      const review = {
        thread_id: TaskId.make("rev-done"),
        state: "passed" as const,
        head: "abc",
        summary: "Big review summary",
        issues: [],
        fixes: 0,
        extra_rounds: 0,
        updated_at: now,
        reviewers: [],
      }
      yield* (yield* TaskRepo).write(
        done.id,
        {
          review,
          summaries: [{ thread_id: TaskId.make("sum-done"), label: "Haiku", state: "done", head: "abc", text: "Big change summary", updated_at: now }],
        },
        now,
      )
      const hidden = yield* tasks.create({ project_id: archivedProj.id, title: "Hidden in archive" }, Actor.user)
      yield* projects.update(archivedProj.id, { archived: true })

      const stream = yield* take(undefined, 5, COMPACT).pipe(Effect.forkChild)
      yield* Effect.yieldNow
      yield* tasks.update(todo.id, { starred: true }, Actor.user)
      yield* tasks.create({ project_id: activeProj.id, title: "Brand new" }, Actor.user)
      yield* projects.update(archivedProj.id, { archived: false })

      const got = yield* Fiber.join(stream)
      assert.deepStrictEqual(
        got.map((m) => m.type),
        ["hello", "snapshot", "task_patch", "task", "resync"],
      )
      const [h, snap, patchMsg] = got
      if (h?.type !== "hello" || snap?.type !== "snapshot" || !("compact" in snap)) assert.fail("expected compact snapshot")
      const titles = snap.tasks.map((t) => t.title)
      assert.strictEqual(snap.compact, true)
      assert.includeMembers(titles, ["Todo task", "Done task"])
      assert.notInclude(titles, "Hidden in archive")
      const expanded = expandTask(snap.tasks.find((t) => t.id === done.id) ?? assert.fail("missing done task"))
      assert.deepStrictEqual([expanded.detail_omitted, expanded.review, expanded.summaries], [true, null, []])
      if (patchMsg?.type === "task_patch") assert.deepStrictEqual([patchMsg.id, patchMsg.patch.starred, patchMsg.patch.description], [todo.id, true, undefined])

      // Re-archive, take a disconnected compact snapshot, verify normal resume works, then unarchive -> resync on resume.
      yield* projects.update(archivedProj.id, { archived: true })
      const [h2, s2] = yield* take(undefined, 2, COMPACT)
      if (h2?.type !== "hello" || s2?.type !== "snapshot") assert.fail("expected hello + snapshot")
      assert.notInclude(
        s2.tasks.map((t) => t.id),
        hidden.id,
      )
      yield* tasks.update(todo.id, { starred: false }, Actor.user)
      assert.deepStrictEqual(
        (yield* take({ boot: h2.boot, seq: s2.seq }, 2, COMPACT)).map((m) => m.type),
        ["hello", "task"],
      )
      yield* projects.update(archivedProj.id, { archived: false })
      const resumed = yield* board.watch({ boot: h2.boot, seq: s2.seq }, COMPACT).pipe(Stream.runCollect)
      assert.deepStrictEqual([resumed[0]?.type, resumed.at(-1)?.type], ["hello", "resync"])
      yield* (yield* Reactor).idle
    }),
  )
})
