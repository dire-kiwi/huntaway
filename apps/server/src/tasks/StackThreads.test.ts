import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import type { Scope } from "effect"
import { TestClock } from "effect/testing"
import type { Task } from "@huntaway/contracts"
import { gitRepo, TestBoard } from "@huntaway/testing"
import { Prompts } from "../agents/Prompts.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { Actor } from "../platform/Changes.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { StackThreads } from "./StackThreads.ts"
import { TaskRepo } from "./TaskRepo.ts"
import { Tasks } from "./Tasks.ts"
import { deq, eq, isFalse, isNull, isTrue, tag } from "./tests/helpers.ts"

const settled = Effect.flatMap(Reactor, (r) => r.idle)
const startFrom = (t: Task, below: Task | null) =>
  Effect.orDie(
    Effect.flatMap(Tasks, (tasks) => tasks.change(t.id, () => ({ start_from: below === null ? null : { type: "task", task_id: below.id } }), Actor.user)),
  )
const startFromSettled = (t: Task, below: Task | null) => Effect.tap(startFrom(t, below), settled)
const deleteSettled = (id: Task["id"]) =>
  Effect.tap(Effect.orDie(Effect.flatMap(TaskDeletion, (d) => d.delete(id, { deleteBranch: false }, Actor.user))), settled)
const markDone = (t: Task, resolution: "done" | "not_done" = "done") =>
  Effect.tap(Effect.orDie(Effect.flatMap(Tasks, (tasks) => tasks.change(t.id, () => ({ status: "done", resolution }), Actor.user))), settled)
const parentOf = (id: Task["id"]) => Effect.flatMap(TaskRepo, (r) => Effect.map(r.get(id), (t) => (t === null ? "gone" : t.parent_id)))
const sys = (id: Task["id"]) => Effect.flatMap(Prompts, (p) => p.system(id, { codex: false, permission_mode: "default" }))
const addOn = (project_id: Task["project_id"], title: string, below: Task) =>
  Effect.flatMap(
    Effect.orDie(Effect.flatMap(Tasks, (tasks) => tasks.create({ project_id: project_id ?? assert.fail("no project"), title }, Actor.user))),
    (t) => startFrom(t, below),
  )

const board = Effect.gen(function* () {
  const [threads, tasks, repo] = [yield* StackThreads, yield* Tasks, yield* TaskRepo]
  const me = yield* (yield* Profiles).create({ name: "me" })
  const project = yield* (yield* Projects).create({ profile_id: me.id, name: "Web", key: "WEB", repo_path: yield* gitRepo })
  const a = yield* tasks.create({ project_id: project.id, title: "Sign-in" }, Actor.user)
  const b = yield* addOn(project.id, "Admin portal", a)
  const c = yield* addOn(project.id, "Word import", b)
  const lone = yield* tasks.create({ project_id: project.id, title: "Unrelated" }, Actor.user)
  return { project, a, b, c, lone, threads, tasks, repo }
}).pipe(Effect.orDie)

type Env = StackThreads | Tasks | TaskRepo | Prompts | Reactor | TaskDeletion | Profiles | Projects | Scope.Scope | Effect.Services<typeof gitRepo>
const test =
  (name: string) =>
  <E>(body: Effect.Effect<void, E, Env>) =>
    it.effect(name, () => body.pipe(Effect.scoped, Effect.provide(TestBoard())))

describe("StackThreads", () => {
  test("makes a stack's thread once, under its bottom, and forbids board/graph references to it")(
    Effect.gen(function* () {
      const { project, a, b, c, lone, threads, tasks } = yield* board
      const made = yield* threads.thread(c.id)
      deq(
        [made.key, made.title, made.task_type, made.parent_id, made.project_id, made.status, made.use_worktree],
        ["WEB-5", "Stack: Sign-in", "stack", a.id, project.id, "todo", false],
      )
      eq((yield* threads.thread(b.id)).id, made.id)
      eq((yield* threads.thread(made.id)).id, made.id)
      eq((yield* threads.find(a))?.id, made.id)
      eq(yield* tag(threads.thread(lone.id)), "Invalid")
      isNull(yield* threads.find(lone))
      eq(yield* tag(tasks.update(made.id, { status: "in_review" }, Actor.user)), "Invalid")
      for (const patch of [{ depends_on: [made.id] }, { merges_into: made.id }, { start_from: { type: "task" as const, task_id: made.id } }])
        eq(yield* tag(tasks.update(lone.id, patch, Actor.user)), "Invalid")
    }),
  )

  test("tells a level to refer stack management to the thread, making it, and the thread of its stack")(
    Effect.gen(function* () {
      const prompts = yield* Prompts
      const { a, b, c, lone, threads } = yield* board
      const level = yield* sys(b.id)
      const thread = yield* threads.thread(a.id)
      isTrue(level.includes(`This task is level 2 of 3 of a stack ("Sign-in"), whose own thread, ${thread.key}, manages the stack`), level)
      isFalse((yield* sys(lone.id)).includes("manages the stack"))
      const told = yield* sys(thread.id)
      isTrue(told.startsWith(`You look after one stack of tasks on the Huntaway board`), told)
      isTrue(told.includes('Your stack, as it was when this run started: "Sign-in"'), told)
      isTrue(told.includes(`1. WEB-1 [todo] Sign-in (id ${a.id})`) && told.includes(`2. WEB-2 [todo] Admin portal (id ${b.id}), lands after WEB-1`), told)
      isTrue(told.includes(`3. WEB-3 [todo] Word import (id ${c.id}), lands after WEB-2`), told)
      eq(yield* prompts.start(thread.id, "Restack it, please."), "Restack it, please.")
    }),
  )

  test("stays with the stack when its bottom is deleted, and goes with the last of it")(
    Effect.gen(function* () {
      const { a, b, c, threads, tasks, repo } = yield* board
      const made = yield* threads.thread(b.id)
      yield* tasks.delete(a.id, { deleteBranch: false }, Actor.user)
      eq((yield* repo.get(made.id))?.parent_id, b.id)
      eq((yield* threads.thread(c.id)).id, made.id)
      yield* tasks.delete(c.id, { deleteBranch: false }, Actor.user)
      yield* tasks.delete(b.id, { deleteBranch: false }, Actor.user)
      isNull(yield* repo.get(made.id))
    }),
  )

  test("keeps the thread with the stack when its merged bottom is deleted, which unstacks the levels first")(
    Effect.gen(function* () {
      const { a, b, c, threads } = yield* board
      const made = yield* threads.thread(c.id)
      yield* markDone(a)
      yield* deleteSettled(a.id)
      eq(yield* parentOf(made.id), b.id)
      eq((yield* threads.thread(c.id)).id, made.id)
      yield* markDone(b)
      yield* deleteSettled(b.id)
      eq(yield* parentOf(made.id), "gone")
    }),
  )

  test("follows the stack's bottom, and the part a split takes, and goes once there's no stack")(
    Effect.gen(function* () {
      const { a, b, c, lone, threads } = yield* board
      const made = yield* threads.thread(b.id)
      for (const [task, below, want] of [
        [a, lone, lone.id],
        [a, null, a.id],
        [b, null, b.id],
      ] as const) {
        yield* startFromSettled(task, below)
        eq(yield* parentOf(made.id), want)
      }
      eq((yield* threads.thread(c.id)).id, made.id)
      eq(yield* tag(threads.thread(a.id)), "Invalid")
      yield* deleteSettled(b.id)
      eq(yield* parentOf(made.id), c.id)
      yield* markDone(c, "not_done")
      eq(yield* parentOf(made.id), "gone")
    }),
  )

  test("stays with the stack when a middle level is deleted, held for the user, and once it's restacked")(
    Effect.gen(function* () {
      const { a, b, c, threads, repo } = yield* board
      const made = yield* threads.thread(c.id)
      yield* deleteSettled(b.id)
      eq((yield* repo.get(c.id))?.status, "needs_attention")
      eq(yield* parentOf(made.id), c.id)
      const told = yield* sys(made.id)
      isTrue(told.includes(`the level below WEB-3 ("Word import", id ${c.id}) was deleted`), told)
      yield* startFromSettled(c, a)
      eq(yield* parentOf(made.id), a.id)
      eq((yield* threads.thread(c.id)).id, made.id)
    }),
  )

  test("follows the levels on a deleted middle level that's still a stack, flagged or not")(
    Effect.gen(function* () {
      const { a, b, c, threads, tasks, repo } = yield* board
      const d = yield* addOn(a.project_id, "Export", c)
      const made = yield* threads.thread(d.id)
      yield* tasks.change(c.id, () => ({ running: true }), Actor.user).pipe(Effect.orDie, Effect.tap(settled))
      yield* deleteSettled(b.id)
      assert.notStrictEqual((yield* repo.get(c.id))?.status, "needs_attention")
      eq(yield* parentOf(made.id), c.id)
      eq((yield* threads.thread(d.id)).id, made.id)
    }),
  )

  test("keeps the stack's thread when a merged level above the bottom is deleted")(
    Effect.gen(function* () {
      const { a, b, c, threads } = yield* board
      const d = yield* addOn(a.project_id, "Export", c)
      const made = yield* threads.thread(d.id)
      for (const t of [a, b]) yield* markDone(t)
      yield* deleteSettled(b.id)
      eq(yield* parentOf(made.id), c.id)
      eq((yield* threads.thread(d.id)).id, made.id)
    }),
  )

  test("keeps the older thread when two stacks are joined, whichever side it's on")(
    Effect.gen(function* () {
      const { project, a, b, c, threads, tasks } = yield* board
      const x = yield* tasks.create({ project_id: project.id, title: "Other" }, Actor.user).pipe(Effect.orDie)
      const y = yield* addOn(project.id, "Other on it", x)
      const older = yield* threads.thread(y.id)
      yield* TestClock.adjust("1 second")
      const newer = yield* threads.thread(c.id)
      yield* settled
      yield* startFromSettled(x, c)
      eq(yield* parentOf(newer.id), "gone")
      eq(yield* parentOf(older.id), a.id)
      eq((yield* threads.thread(b.id)).id, older.id)
    }),
  )
})
