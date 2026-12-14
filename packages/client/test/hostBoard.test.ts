import { describe, expect, it } from "@effect/vitest"
import { AgentConfigId, type BoardMessage, compactTask, HostId, PenId, ProfileId, ProjectId, TaskId, Timestamp } from "@huntaway/contracts"
import { applyBoardEvent, emptyHostBoard, type HostBoard } from "../src/index.ts"
import { config, pen, profile, project, settings, snapshot, task, usage } from "./fixtures.ts"

const H = HostId.make("host-a")
const T1 = TaskId.make("task-1")
const T2 = TaskId.make("task-2")
const LATER = Timestamp.make("2026-11-02T09:00:00.000Z")
const fold = (messages: ReadonlyArray<BoardMessage>, from: HostBoard = emptyHostBoard(H)): HostBoard => messages.reduce(applyBoardEvent, from)
const loaded = (): HostBoard =>
  fold([{ type: "hello", host_id: H, boot: "boot-1", seq: 1 }, snapshot({ tasks: [task(), task({ id: T2, number: 2, key: "DEMO-2" })] })])

const isMessage = (u: unknown): u is BoardMessage => typeof u === "object" && u !== null && "type" in u

describe("applyBoardEvent", () => {
  it("loads hello + snapshot and applies every event kind in seq order", () => {
    const board = loaded()
    expect([board.host_id, board.boot, board.seq, [...board.tasks.keys()], board.tasks.get(T1)?.host_id]).toEqual([H, "boot-1", 1, [T1, T2], H])
    expect([board.profiles.map((p) => [p.name, p.host_id]), board.configs.map((c) => c.host_id), board.projects.map((p) => p.key)]).toEqual([
      [["Default", H]],
      [H],
      ["DEMO"],
    ])
    const archivedAt = Timestamp.make("2026-11-03T00:00:00.000Z")
    const P2 = ProjectId.make("project-2")
    const steps: ReadonlyArray<[BoardMessage, (b: HostBoard) => void]> = [
      [{ type: "task", seq: 2, task: task({ title: "Renamed", updated_at: LATER }) }, (b) => expect(b.tasks.get(T1)?.title).toBe("Renamed")],
      [{ type: "task_patch", seq: 3, id: T1, patch: { starred: true } }, (b) => expect(b.tasks.get(T1)).toMatchObject({ starred: true, title: "Renamed" })],
      [{ type: "task", seq: 4, task: task({ id: TaskId.make("task-3"), title: "New" }) }, (b) => expect(b.tasks.get(TaskId.make("task-3"))?.title).toBe("New")],
      [{ type: "task_deleted", seq: 5, id: T2, project_id: ProjectId.make("project-1") }, (b) => expect(b.tasks.has(T2)).toBe(false)],
      [
        { type: "project", seq: 6, project: project({ id: P2, name: "Other", key: "OTH" }) },
        (b) => expect(b.projects.map((p) => p.key)).toEqual(["DEMO", "OTH"]),
      ],
      [
        { type: "project", seq: 7, project: project({ id: P2, name: "Other", key: "OTH", archived_at: archivedAt }) },
        (b) => expect([b.projects.map((p) => p.key), b.archived.map((p) => p.key)]).toEqual([["DEMO"], ["OTH"]]),
      ],
      [
        { type: "project", seq: 8, project: project({ id: P2, name: "Other", key: "OTH" }) },
        (b) => expect([b.projects.map((p) => p.key), b.archived]).toEqual([["DEMO", "OTH"], []]),
      ],
      [
        { type: "project_deleted", seq: 9, id: ProjectId.make("project-1") },
        (b) => expect([b.projects.map((p) => p.key), [...b.tasks.keys()]]).toEqual([["OTH"], []]),
      ],
      [
        {
          type: "profiles_changed",
          seq: 10,
          profiles: [profile({ name: "Renamed" })],
          configs: [config(), config({ id: AgentConfigId.make("config-2"), name: "Two" })],
        },
        (b) => expect([b.profiles.map((p) => p.name), b.configs.map((c) => c.name)]).toEqual([["Renamed"], ["Claude", "Two"]]),
      ],
      [{ type: "settings_changed", seq: 11, settings: settings({ default_model: "opus" }) }, (b) => expect(b.settings.default_model).toBe("opus")],
      [
        { type: "pens", seq: 12, profile_id: ProfileId.make("profile-1"), pens: [pen()] },
        (b) => expect(b.pens.map((p) => [p.name, p.host_id])).toEqual([["Pen", H]]),
      ],
      [{ type: "usage", seq: 13, usage: usage({ plan: "max" }) }, (b) => expect(b.usage.get(config().id)?.plan).toBe("max")],
      [{ type: "checkpoints", seq: 14, task_id: T1 }, (b) => expect(b.checkpoints.get(T1)).toBe(14)],
    ]
    let b = board
    for (const [event, check] of steps) {
      b = applyBoardEvent(b, event)
      check(b)
      expect(b.seq).toBe(event.seq)
    }
  })

  it("replaces pens per profile and ignores stale, duplicate, resync, repeated hello, and unknown events", () => {
    const other = ProfileId.make("profile-2")
    const pensBoard = fold(
      [
        { type: "pens", seq: 2, profile_id: ProfileId.make("profile-1"), pens: [pen()] },
        { type: "pens", seq: 3, profile_id: other, pens: [pen({ id: PenId.make("pen-2"), profile_id: other, name: "Theirs" })] },
        { type: "pens", seq: 4, profile_id: ProfileId.make("profile-1"), pens: [] },
      ],
      loaded(),
    )
    expect(pensBoard.pens.map((p) => p.name)).toEqual(["Theirs"])

    const newer = applyBoardEvent(loaded(), { type: "task", seq: 5, task: task({ title: "Newer", updated_at: LATER }) })
    expect(applyBoardEvent(newer, { type: "task", seq: 4, task: task({ title: "Older" }) })).toBe(newer)
    expect(applyBoardEvent(newer, { type: "task", seq: 5, task: task({ title: "Again" }) })).toBe(newer)
    expect(newer.tasks.get(T1)?.title).toBe("Newer")

    const deleted = applyBoardEvent(loaded(), { type: "task_deleted", seq: 6, id: T1, project_id: ProjectId.make("project-1") })
    expect(applyBoardEvent(deleted, { type: "task", seq: 5, task: task({ title: "Late" }) }).tasks.has(T1)).toBe(false)

    const board = loaded()
    expect(applyBoardEvent(board, { type: "resync", seq: 7 })).toBe(board)
    expect(applyBoardEvent(board, { type: "hello", host_id: H, boot: "boot-1", seq: 7 })).toBe(board)
    const unknown: unknown = { type: "something_newer", seq: 7 }
    const after = isMessage(unknown) ? applyBoardEvent(board, unknown) : board
    expect([after.tasks, after.projects]).toEqual([board.tasks, board.projects])
  })

  it("preserves unchanged object identity, handles new-boot snapshots, and expands compact snapshots", () => {
    const board = loaded()
    const next = applyBoardEvent(board, { type: "task", seq: 2, task: task({ id: T2, number: 2, key: "DEMO-2", title: "Changed" }) })
    expect(next.tasks.get(T1)).toBe(board.tasks.get(T1))
    expect(next.tasks.get(T2)).not.toBe(board.tasks.get(T2))
    expect(next.projects).toBe(board.projects)
    expect(next.profiles).toBe(board.profiles)
    const same = applyBoardEvent(next, { type: "task", seq: 3, task: task() })
    expect([same.tasks === next.tasks, same.seq]).toEqual([true, 3])
    const again = applyBoardEvent(same, snapshot({ seq: 9, tasks: [task(), task({ id: T2, number: 2, key: "DEMO-2", title: "Changed again" })] }))
    expect([
      again.tasks.get(T1) === board.tasks.get(T1),
      again.tasks.get(T2)?.title,
      again.projects === board.projects,
      again.settings === board.settings,
      again.seq,
    ]).toEqual([true, "Changed again", true, true, 9])

    const b = applyBoardEvent(fold([{ type: "task", seq: 50, task: task({ title: "Old boot" }) }], loaded()), {
      type: "hello",
      host_id: H,
      boot: "boot-2",
      seq: 0,
    })
    expect(b.seq).toBe(50)
    const fresh = applyBoardEvent(b, snapshot({ seq: 2, tasks: [] }))
    expect([fresh.boot, fresh.seq, fresh.tasks.size]).toEqual(["boot-2", 2, 0])

    const base = snapshot({ tasks: [task(), task({ id: T2, number: 2, key: "DEMO-2" })] })
    const compactSnap: BoardMessage = {
      type: "snapshot",
      compact: true,
      seq: base.seq,
      profiles: base.profiles,
      configs: base.configs,
      projects: base.projects,
      archived_projects: base.archived_projects,
      tasks: base.tasks.map(compactTask),
      pens: base.pens,
      settings: base.settings,
      usage: base.usage,
      approvals: base.approvals,
    }
    const fromCompact = fold([{ type: "hello", host_id: H, boot: "boot-1", seq: 1 }, compactSnap])
    expect([...fromCompact.tasks.keys()]).toEqual([...board.tasks.keys()])
    for (const [id, expected] of board.tasks) expect(fromCompact.tasks.get(id)).toMatchObject(expected)
    expect(applyBoardEvent(fromCompact, compactSnap).tasks).toBe(fromCompact.tasks)
  })
})
