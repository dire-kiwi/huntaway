import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, Stream } from "effect"
import type { FileSystem, Scope } from "effect"
import { PenId, ProfileId } from "@huntaway/contracts"
import type { BoardEvent, Pen, PenColor, Task, TaskId, TaskPatch } from "@huntaway/contracts"
import { tempDir, TestBoard } from "@huntaway/testing"
import { Board } from "../board/Board.ts"
import { Actor } from "../platform/Changes.ts"
import { Events } from "../platform/Events.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { PEN_COLORS } from "./penChecks.ts"
import { Pens } from "./Pens.ts"
import { Tasks } from "./Tasks.ts"
import { deq, eq, isFalse, isNull, tag } from "./tests/helpers.ts"

const names = (pens: ReadonlyArray<Pen>) => pens.map((p) => [p.name, p.task_count])
const pen = (task: Task) => task.pen_id
const upd = (id: TaskId, patch: TaskPatch) => Effect.flatMap(Tasks, (tasks) => tasks.update(id, patch, Actor.user))

const board = Effect.gen(function* () {
  const [pens, projects, tasks, dir] = [yield* Pens, yield* Projects, yield* Tasks, yield* tempDir]
  const profile = (yield* (yield* Profiles).create({ name: "personal" })).id
  const web = yield* projects.create({ profile_id: profile, name: "web", key: "WEB", repo_path: `${dir}/web` })
  const api = yield* projects.create({ profile_id: profile, name: "api", key: "API", repo_path: `${dir}/api` })
  const webTask = yield* tasks.create({ project_id: web.id, title: "Web thing" }, Actor.user)
  const apiTask = yield* tasks.create({ project_id: api.id, title: "API thing" }, Actor.user)
  const scratch = yield* tasks.create({ profile_id: profile, title: "Notes" }, Actor.user)
  const mk = (name: string, more?: { readonly active?: boolean; readonly color?: PenColor }) => pens.create({ profile_id: profile, name, ...more })
  return { pens, tasks, profile, webTask, apiTask, scratch, mk }
})

type Env = Pens | Tasks | Profiles | Projects | Events | Board | FileSystem.FileSystem | Scope.Scope
const test =
  (name: string) =>
  <E>(body: Effect.Effect<void, E, Env>) =>
    it.effect(name, () => body.pipe(Effect.scoped, Effect.provide(TestBoard())))

describe("Pens", () => {
  test("arranges tasks from every project and none into pens, by name in any case, made when missing")(
    Effect.gen(function* () {
      const { pens, tasks, profile, webTask, apiTask, scratch, mk } = yield* board
      const today = yield* mk("  Today  ")
      deq([today.name, today.position, today.active, today.color, today.task_count, today.thread_id], ["Today", 1, true, "blue", 0, null])
      eq(pen(yield* upd(webTask.id, { pen: "today" })), today.id)
      eq(pen(yield* upd(apiTask.id, { pen: "Today" })), today.id)
      const parked = pen(yield* upd(scratch.id, { pen: "Parked" }))
      deq(names(yield* pens.list(profile)), [
        ["Today", 2],
        ["Parked", 1],
      ])
      assert.isNotNull(parked)
      if (parked === null) return
      const later = yield* pens.update(parked, { active: false, name: "Later on", index: 0 })
      deq([later.active, later.name], [false, "Later on"])
      deq(
        (yield* pens.list(profile)).map((p) => [p.name, p.position, p.active]),
        [
          ["Later on", 1, false],
          ["Today", 2, true],
        ],
      )
      deq([(yield* pens.update(parked, { active: true })).active, (yield* pens.list(profile))[0]?.name], [true, "Later on"])
      isFalse((yield* mk("Someday", { active: false })).active)
      for (const [eff, want] of [
        [tag(pens.update(today.id, { name: "later ON" })), "Conflict"],
        [tag(mk("TODAY")), "Conflict"],
        [tag(mk("  ")), "Invalid"],
        [tag(mk("x".repeat(61))), "Invalid"],
        [tag(upd(webTask.id, { pen: "x".repeat(61) })), "Invalid"],
      ] as const)
        eq(yield* eff, want)
      isNull(pen(yield* upd(apiTask.id, { pen: "" })))
      deq(yield* pens.delete(today.id, Actor.user), [webTask.id])
      isNull(pen(yield* tasks.get(webTask.id)))
      deq(names(yield* pens.list(profile)), [
        ["Later on", 1],
        ["Someday", 0],
      ])
      isNull(pen(yield* upd(scratch.id, { pen_id: null })))
      eq(yield* tag(pens.delete(today.id, Actor.user)), "PenNotFound")
      eq(yield* tag(pens.update(today.id, { active: true })), "PenNotFound")
    }),
  )

  test("keeps another profile's pens out of reach and includes all profiles in snapshot")(
    Effect.gen(function* () {
      const { pens, webTask, mk } = yield* board
      const other = yield* (yield* Profiles).create({ name: "work" })
      const theirs = yield* pens.create({ profile_id: other.id, name: "Secret" })
      const refused = yield* Effect.flip(upd(webTask.id, { pen_id: theirs.id }))
      deq(refused._tag === "NotFound" ? [refused.what, refused.id] : refused._tag, ["pen", theirs.id])
      assert.notStrictEqual(pen(yield* upd(webTask.id, { pen: "Secret" })), theirs.id)
      deq(names(yield* pens.list(other.id)), [["Secret", 0]])
      eq(yield* tag(pens.list(ProfileId.make("nobody"))), "ProfileNotFound")
      yield* mk("Today")
      deq((yield* (yield* Board).snapshot(0)).pens.map((p) => p.name).toSorted(), ["Secret", "Secret", "Today"])
    }),
  )

  test("tells the boards: `pens` with the profile's pens, and a task event for each task a deleted pen leaves")(
    Effect.gen(function* () {
      const events = yield* Events
      const { pens, profile, webTask, mk } = yield* board
      const watch = yield* events.watch(undefined)
      const seen = yield* watch.live.pipe(Stream.take(6), Stream.runCollect, Effect.forkChild)
      const today = yield* mk("Today")
      yield* upd(webTask.id, { pen: "Parked" })
      yield* upd(webTask.id, { pen_id: today.id })
      yield* pens.delete(today.id, Actor.user)
      const said = (e: BoardEvent) =>
        e.type === "pens"
          ? `pens ${e.profile_id === profile ? e.pens.map((p) => p.name).join(",") : "?"}`
          : e.type === "task"
            ? `task ${e.task.pen_id === null ? "out" : "in"}`
            : e.type
      deq((yield* Fiber.join(seen)).map(said), ["pens Today", "pens Today,Parked", "task in", "task in", "task out", "pens Parked"])
      const before = yield* events.seq
      eq(yield* tag(upd(webTask.id, { pen: "Never", title: " " })), "Invalid")
      eq(yield* events.seq, before)
      deq(names(yield* pens.list(profile)), [["Parked", 0]])
    }),
  )

  test("gives each new pen a colour the profile's other pens don't have, else one the fewest have")(
    Effect.gen(function* () {
      const { pens, mk } = yield* board
      const made: Array<Pen> = []
      for (let i = 0; i < PEN_COLORS.length; i++) made.push(yield* mk(`Pen ${i}`))
      deq(
        made.map((p) => p.color),
        [...PEN_COLORS],
      )
      const other = yield* (yield* Profiles).create({ name: "work" })
      eq((yield* pens.create({ profile_id: other.id, name: "Theirs" })).color, "blue")
      const [first, fourth] = [made[0], made[3]]
      if (fourth === undefined || first === undefined) return
      yield* pens.delete(fourth.id, Actor.user)
      eq((yield* mk("Fourth again")).color, fourth.color)
      eq((yield* pens.update(first.id, { color: "green" })).color, "green")
      for (const [name, color] of [
        ["Blue again", "blue"],
        ["Blue twice", "blue"],
        ["Orange twice", "orange"],
      ] as const)
        eq((yield* mk(name)).color, color)
      eq((yield* mk("Today", { color: "teal" })).color, "teal")
    }),
  )

  test("manages pens/pen threads: creation, exclusions, renames and deletion")(
    Effect.gen(function* () {
      const { pens, tasks, profile, webTask, scratch, mk } = yield* board
      const pensThread = yield* pens.thread(profile)
      deq(
        [pensThread.task_type, pensThread.project_id, pensThread.title, pensThread.title_pinned, pensThread.status, pensThread.key],
        ["pens", null, "Pens", true, "todo", `S-${scratch.number + 1}`],
      )
      eq((yield* pens.thread(profile)).id, pensThread.id)
      eq(yield* tag(pens.thread(ProfileId.make("nobody"))), "ProfileNotFound")
      const today = yield* mk("Today")
      const own = yield* pens.penThread(today.id)
      deq([own.task_type, own.title, own.key], ["pen", "Pen: Today", `S-${scratch.number + 2}`])
      eq((yield* pens.list(profile)).find((p) => p.id === today.id)?.thread_id, own.id)
      eq((yield* pens.penThread(today.id)).id, own.id)
      yield* tasks.delete(own.id, { deleteBranch: false }, Actor.user)
      const thread = yield* pens.penThread(today.id)
      assert.notStrictEqual(thread.id, own.id)
      eq(yield* tag(pens.penThread(PenId.make("gone"))), "PenNotFound")
      eq(yield* tag(upd(pensThread.id, { pen: "Today" })), "Invalid")
      eq(yield* tag(upd(thread.id, { pen: "Today" })), "Invalid")
      isNull(pen(yield* upd(thread.id, { pen: null })))
      yield* upd(webTask.id, { pen_id: today.id })
      eq((yield* pens.update(today.id, { name: "This week" })).thread_id, thread.id)
      eq((yield* tasks.get(thread.id)).title, "Pen: This week")
      eq(yield* tag(pens.delete(today.id, { _tag: "Agent", task_id: thread.id })), "Conflict")
      yield* pens.delete(today.id, Actor.user)
      eq(yield* tag(tasks.get(thread.id)), "TaskNotFound")
      isNull(pen(yield* tasks.get(webTask.id)))
    }),
  )
})
