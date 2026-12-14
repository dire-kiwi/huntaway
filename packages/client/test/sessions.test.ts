import { describe, expect, it } from "@effect/vitest"
import { Cause, Deferred, Effect, Option } from "effect"
import { AsyncResult, AtomRegistry } from "effect/reactivity"
import { Conflict, PROTOCOL, type Task, TaskId, Timestamp } from "@huntaway/contracts"
import { boardAtom, callRpc, hostBoardAtom, hostSessionAtom, optimisticMove, taskAtom } from "../src/index.ts"
import { fakeHost } from "./fakeHost.ts"
import { info, snapshot, task } from "./fixtures.ts"
import { mount, registryFor, until } from "./registry.ts"

const T1 = TaskId.make("task-1")
const LATER = Timestamp.make("2026-11-02T09:00:00.000Z")
const titleOf = (id: string) => (b: { readonly tasks: Readonly<Record<string, { readonly title: string }>> }) => b.tasks[id]?.title

describe("sessions and the board", () => {
  it.effect("folds live board events, handles drop/reconnect replay, resync, new boot, and auth refusal", () =>
    Effect.gen(function* () {
      const a = yield* fakeHost("host-a")
      const registry = yield* registryFor(a)
      const board = yield* until(registry, boardAtom, (b) => b.loaded)
      expect([board.authed, board.connected, board.localHostId, Object.keys(board.tasks), board.tasks[T1]?.host_id]).toEqual([true, true, a.id, [T1], a.id])
      expect(board.hosts.map((h) => [h.id, h.name, h.local, h.connected])).toEqual([[a.id, "host-a's machine", true, true]])

      yield* a.emit({ type: "task", task: task({ title: "Before", updated_at: LATER }) })
      yield* until(registry, boardAtom, (b) => titleOf(T1)(b) === "Before")
      yield* a.drop
      const offline = yield* until(registry, boardAtom, (b) => !b.connected)
      expect([offline.authed, offline.loaded, titleOf(T1)(offline), registry.get(hostSessionAtom(a.id)).state._tag]).toEqual([true, true, "Before", "offline"])
      yield* a.emit({ type: "task", task: task({ title: "Meanwhile", updated_at: LATER }) })
      yield* a.reconnect
      const back = yield* until(registry, boardAtom, (b) => b.connected && titleOf(T1)(b) === "Meanwhile")
      expect([a.subscriptions, back.loaded]).toEqual([[undefined, { boot: "boot-1", seq: 2 }], true])

      yield* a.refuse
      const refused = yield* until(registry, boardAtom, (b) => b.authed === false)
      expect([refused.connected, registry.get(hostSessionAtom(a.id)).state._tag]).toEqual([false, "unauthorized"])
    }).pipe(Effect.scoped),
  )

  it.effect("takes a fresh snapshot after resync and after host restart", () =>
    Effect.gen(function* () {
      const a = yield* fakeHost("host-a")
      const registry = yield* registryFor(a)
      yield* until(registry, boardAtom, (b) => b.loaded)
      a.snapshot = snapshot({ seq: 5, tasks: [task({ title: "From the snapshot" })] })
      yield* a.resync
      yield* until(registry, boardAtom, (b) => titleOf(T1)(b) === "From the snapshot")
      expect(a.subscriptions.at(-1)).toBeUndefined()
      yield* a.drop
      a.boot = "boot-2"
      a.snapshot = snapshot({ seq: 1, tasks: [task({ title: "After the restart" })] })
      yield* a.reconnect
      yield* until(registry, boardAtom, (b) => titleOf(T1)(b) === "After the restart")
      expect(a.subscriptions.at(-1)).toEqual({ boot: "boot-1", seq: 5 })
      expect(Option.getOrUndefined(AsyncResult.value(registry.get(hostBoardAtom(a.id))))).toMatchObject({ boot: "boot-2", seq: 1 })
    }).pipe(Effect.scoped),
  )

  it.effect("detects protocol mismatch and isolates per-host sessions and RPCs", () =>
    Effect.gen(function* () {
      const mismatch = yield* fakeHost("host-a")
      mismatch.on("host.info", () => Effect.succeed(info("host-a", { protocol: PROTOCOL + 1 })))
      const reg1 = yield* registryFor(mismatch)
      reg1.mount(boardAtom)
      expect((yield* until(reg1, hostSessionAtom(mismatch.id), (s) => s.state._tag === "needs_update")).state).toEqual({
        _tag: "needs_update",
        protocol: PROTOCOL + 1,
      })

      const a = yield* fakeHost("host-a")
      const b = yield* fakeHost("host-b")
      b.snapshot = snapshot({ tasks: [task({ title: "On b" })] })
      b.on("tasks.get", () => Effect.succeed(task({ title: "Got from b" })))
      const registry = yield* registryFor(a, b)
      yield* until(registry, boardAtom, (x) => x.loaded)
      const onB = yield* until(registry, hostBoardAtom(b.id), (r) => r._tag === "Success")
      expect([onB._tag === "Success" && onB.value.tasks.get(T1)?.title, registry.get(hostSessionAtom(b.id)).info?.host_name, a.builds(), b.builds()]).toEqual([
        "On b",
        "host-b's machine",
        1,
        1,
      ])
      expect((yield* callRpc(b.id, "tasks.get", { id: "DEMO-1" }).pipe(Effect.provideService(AtomRegistry.AtomRegistry, registry))).title).toBe("Got from b")
      expect([b.calls.map(([m]) => m).includes("tasks.get"), a.calls.map(([m]) => m).includes("tasks.get")]).toEqual([true, false])
      expect([registry.get(taskAtom({ host_id: b.id, id: T1 }))?.title, registry.get(taskAtom({ host_id: a.id, id: T1 }))?.title]).toEqual(["On b", "A task"])
    }).pipe(Effect.scoped),
  )
})

describe("optimistic moves", () => {
  const setup = Effect.gen(function* () {
    const a = yield* fakeHost("host-a")
    const answer = yield* Deferred.make<Task, Conflict>()
    a.on("tasks.update", () => Deferred.await(answer))
    const registry = yield* registryFor(a)
    yield* until(registry, boardAtom, (b) => b.loaded)
    const move = optimisticMove({ host_id: a.id, id: T1 })
    yield* mount(registry, move)
    registry.set(move, { status: "in_progress", position: 3 })
    return { a, answer, registry, move }
  })

  it.effect("applies optimistic move immediately and settles on host event", () =>
    Effect.gen(function* () {
      const { a, answer, registry, move } = yield* setup
      const shown = yield* until(registry, boardAtom, (b) => b.tasks[T1]?.status === "in_progress")
      expect([shown.tasks[T1]?.position, registry.get(taskAtom({ host_id: a.id, id: T1 }))?.status]).toEqual([3, "in_progress"])
      expect(a.calls.filter(([m]) => m === "tasks.update")).toEqual([["tasks.update", { id: T1, patch: { status: "in_progress", position: 3 } }]])
      const moved = task({ status: "in_progress", position: 3, updated_at: LATER })
      yield* a.emit({ type: "task", task: moved })
      yield* Deferred.succeed(answer, moved)
      yield* until(registry, move, (r) => r._tag === "Success" && !r.waiting)
      expect(registry.get(boardAtom).tasks[T1]).toMatchObject({ status: "in_progress", updated_at: LATER })
    }).pipe(Effect.scoped),
  )

  it.effect("rolls back when host refuses the move", () =>
    Effect.gen(function* () {
      const { answer, registry, move } = yield* setup
      yield* until(registry, boardAtom, (b) => b.tasks[T1]?.status === "in_progress")
      yield* Deferred.fail(answer, new Conflict({ reason: "todos_unfinished", detail: "its todo list is not done" }))
      const failed = yield* until(registry, move, AsyncResult.isFailure)
      expect(AsyncResult.isFailure(failed) && Cause.squash(failed.cause)).toBeInstanceOf(Conflict)
      yield* until(registry, boardAtom, (b) => b.tasks[T1]?.status === "todo")
    }).pipe(Effect.scoped),
  )
})
