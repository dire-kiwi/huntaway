import { describe, expect, it } from "@effect/vitest"
import { type BoardMessage, HostId, ProjectId, TaskId, Timestamp } from "@huntaway/contracts"
import {
  applyBoardEvent,
  emptyBoard,
  emptyHostBoard,
  type HostBoard,
  type HostPart,
  mergeBoards,
  type SessionView,
  withPatch,
  withPendingMarks,
} from "../src/index.ts"
import { hostEntry, info, profile, project, snapshot, task } from "./fixtures.ts"

const A = HostId.make("host-a")
const B = HostId.make("host-b")
const T1 = TaskId.make("task-1")
const boardOf = (host: HostId, ...messages: ReadonlyArray<BoardMessage>): HostBoard =>
  [{ type: "hello", host_id: host, boot: "boot", seq: 1 } as const, ...messages].reduce<HostBoard>(applyBoardEvent, emptyHostBoard(host))
const live = (host: string): SessionView => ({ state: { _tag: "live" }, info: info(host) })

describe("mergeBoards", () => {
  it("merges hosts with first-host task precedence, omits archived project tasks, and sorts projects", () => {
    const parts: ReadonlyArray<HostPart> = [
      { host_id: A, session: live("host-a"), board: boardOf(A, snapshot({ tasks: [task({ title: "a's" })] })) },
      {
        host_id: B,
        session: live("host-b"),
        board: boardOf(B, snapshot({ tasks: [task({ title: "b's" }), task({ id: TaskId.make("task-b"), title: "only b's" })] })),
      },
    ]
    const board = mergeBoards(emptyBoard, parts, A)
    expect([board.tasks[T1]?.title, board.tasks[T1]?.host_id, board.tasks["task-b"]?.host_id]).toEqual(["a's", A, B])
    expect([board.profiles.map((p) => p.host_id), board.projects.map((p) => p.host_id), Object.keys(board.hostSettings)]).toEqual([
      [A, B],
      [A, B],
      [A, B],
    ])
    expect(board.hosts.map((h) => [h.id, h.local, h.connected])).toEqual([
      [A, true, true],
      [B, false, true],
    ])

    const P2 = ProjectId.make("project-2")
    const host = boardOf(
      A,
      snapshot({
        projects: [
          project({ name: "zeta" }),
          project({ id: ProjectId.make("project-3"), name: "Alpha 10" }),
          project({ id: ProjectId.make("project-4"), name: "alpha 9" }),
        ],
        archived_projects: [project({ id: P2, name: "Old", archived_at: Timestamp.make("2026-11-03T00:00:00.000Z") })],
        tasks: [task(), task({ id: TaskId.make("task-2"), project_id: P2 })],
      }),
    )
    const sorted = mergeBoards(emptyBoard, [{ host_id: A, session: live("host-a"), board: host }], A)
    expect([Object.keys(sorted.tasks), sorted.projects.map((p) => p.name), sorted.archived.map((p) => p.name)]).toEqual([
      [T1],
      ["alpha 9", "Alpha 10", "zeta"],
      ["Old"],
    ])
  })

  it("tracks authed, connected, and sticky loaded state across local and linked hosts", () => {
    const board = boardOf(A, snapshot())
    const with_ = (session: SessionView, b: HostBoard | undefined) => mergeBoards(emptyBoard, [{ host_id: A, session, board: b }], A)
    const connecting = with_({ state: { _tag: "connecting" }, info: null }, undefined)
    expect([connecting.authed, connecting.connected, connecting.loaded]).toEqual([null, false, false])
    const loaded = with_(live("host-a"), board)
    expect([loaded.authed, loaded.connected, loaded.loaded]).toEqual([true, true, true])
    const offline = with_({ state: { _tag: "offline", since: 0, error: "dropped" }, info: info("host-a") }, board)
    expect([offline.authed, offline.connected, offline.loaded, Object.keys(offline.tasks)]).toEqual([true, false, true, [T1]])
    const refused = with_({ state: { _tag: "unauthorized" }, info: null }, undefined)
    expect([refused.authed, refused.connected, mergeBoards(emptyBoard, [], null).authed]).toEqual([false, false, null])

    const own: HostPart = { host_id: A, session: live("host-a"), board: boardOf(A, snapshot({ profiles: [] })) }
    const linked = (p: Partial<HostPart>): HostPart => ({ host_id: B, session: live("host-b"), board: undefined, entry: hostEntry("host-b"), ...p })
    expect(mergeBoards(emptyBoard, [own], A, false).loaded).toBe(false)
    const waiting = mergeBoards(emptyBoard, [own, linked({ session: { state: { _tag: "connecting" }, info: null } })], A)
    expect([waiting.loaded, waiting.profiles.length, mergeBoards(emptyBoard, [own, linked({})], A).loaded]).toEqual([false, 0, false])
    const both = mergeBoards(waiting, [own, linked({ board: boardOf(B, snapshot({ profiles: [profile()] })) })], A)
    expect([both.loaded, both.profiles.length]).toEqual([true, 1])
    expect(mergeBoards(both, [own, linked({ session: { state: { _tag: "connecting" }, info: null } })], A).loaded).toBe(true)
    const down = { state: { _tag: "offline", since: 0, error: "dropped" }, info: null } as const
    expect(mergeBoards(emptyBoard, [own, linked({ entry: hostEntry("host-b", { connected: false }) })], A).loaded).toBe(true)
    expect(mergeBoards(emptyBoard, [own, linked({ session: down })], A).loaded).toBe(true)
    expect(mergeBoards(emptyBoard, [own, linked({ session: { state: { _tag: "needs_update", protocol: 0 }, info: null } })], A).loaded).toBe(true)
  })

  it("preserves unchanged references and applies optimistic patches and pending marks", () => {
    const first = boardOf(A, snapshot({ tasks: [task(), task({ id: TaskId.make("task-2") })] }))
    const parts = (b: HostBoard): ReadonlyArray<HostPart> => [{ host_id: A, session: live("host-a"), board: b }]
    const before = mergeBoards(emptyBoard, parts(first), A)
    const next = applyBoardEvent(first, { type: "task", seq: 2, task: task({ id: TaskId.make("task-2"), title: "Changed" }) })
    const after = mergeBoards(before, parts(next), A)
    expect(after.tasks).not.toBe(before.tasks)
    expect(after.tasks[T1]).toBe(before.tasks[T1])
    expect(after.projects).toBe(before.projects)
    expect(after.hosts).toBe(before.hosts)
    expect(mergeBoards(after, parts(next), A).tasks).toBe(after.tasks)

    const board = mergeBoards(emptyBoard, [{ host_id: A, session: live("host-a"), board: boardOf(A, snapshot()) }], A)
    expect(withPatch(board, { host_id: A, id: T1 }, { status: "in_progress", position: 7, starred: true, title: "Ignored" }).tasks[T1]).toMatchObject({
      status: "in_progress",
      position: 7,
      starred: true,
      title: "A task",
    })
    expect(withPatch(board, { host_id: B, id: T1 }, { status: "done" })).toBe(board)

    expect(withPendingMarks(board.tasks, [])).toBe(board.tasks)
    const snooze = { host_id: A, id: T1, patch: { remind_at: "2026-11-12T10:00:00.000Z", reminder: "Think it over" } }
    const clear = { host_id: A, id: T1, patch: { remind_at: null } }
    expect(withPendingMarks(board.tasks, [snooze])[T1]).toMatchObject({ remind_at: "2026-11-12T10:00:00.000Z", reminder: "Think it over" })
    expect(withPendingMarks(board.tasks, [snooze, clear])[T1]).toMatchObject({ remind_at: null, reminder: null })
    const renamed = mergeBoards(
      emptyBoard,
      [{ host_id: A, session: live("host-a"), board: boardOf(A, snapshot({ tasks: [task({ title: "Renamed meanwhile" })] })) }],
      A,
    ).tasks
    expect(withPendingMarks(renamed, [{ host_id: A, id: T1, patch: { starred: true } }])[T1]).toMatchObject({ starred: true, title: "Renamed meanwhile" })
    expect(withPendingMarks(board.tasks, [{ host_id: B, id: T1, patch: { starred: true } }])[T1]?.starred).toBe(false)
  })
})
