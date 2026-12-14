import { describe, expect, it } from "@effect/vitest"
import { DateTime } from "effect"
import { HostId, ProfileId, ProjectId, TaskId, Timestamp } from "@huntaway/contracts"
import {
  inboxCountsByProfile,
  nextInboxTaskId,
  NO_PROJECT_FILTER,
  partitionInbox,
  profileInboxTasks,
  type InboxProject,
  type InboxTask,
} from "../../src/components/layout/sidebar/inboxModel"

const HOST = HostId.make("local")
const PROFILE = ProfileId.make("prof-1")
const PROJ_A = ProjectId.make("proj-a")
const PROJ_B = ProjectId.make("proj-b")
const NOW = DateTime.toEpochMillis(DateTime.makeUnsafe("2026-12-10T12:00:00.000Z"))
const ts = (t: string) => Timestamp.make(`2026-12-10T${t}:00.000Z`)
const ids = (list: ReadonlyArray<InboxTask>) => list.map((t) => t.id)

const makeTask = (id: string, overrides: Partial<InboxTask> = {}): InboxTask => ({
  host_id: HOST,
  id: TaskId.make(id),
  profile_id: PROFILE,
  project_id: PROJ_A,
  kind: "task",
  parent_id: null,
  task_type: null,
  group_name: null,
  key: `DEM-${id}`,
  title: `Task ${id}`,
  status: "todo",
  attention_reason: null,
  starred: false,
  remind_at: null,
  branch: null,
  running: false,
  review: null,
  review_unread: false,
  settled_at: null,
  last_activity_at: ts("10:00"),
  updated_at: ts("10:00"),
  ...overrides,
})

describe("inboxModel", () => {
  const projects: ReadonlyArray<InboxProject> = [
    { id: PROJ_A, name: "Alpha" },
    { id: PROJ_B, name: "Beta" },
  ]
  const projectOf = (t: InboxTask) => projects.find((p) => p.id === t.project_id)
  const part = (tasks: ReadonlyArray<InboxTask>, opts: Partial<Parameters<typeof partitionInbox>[1]> = {}) =>
    partitionInbox(tasks, { now: NOW, sort: "priority", projectFilter: null, search: "", projectOf, ...opts })

  it("partitions threads into pinned, inbox, snoozed, backlog, and settled", () => {
    const b = part([
      makeTask("todo", { status: "todo", last_activity_at: ts("11:00") }),
      makeTask("attention", { status: "needs_attention", last_activity_at: ts("08:00") }),
      makeTask("review", { status: "in_review", review_unread: true, last_activity_at: ts("09:00") }),
      makeTask("running", { status: "in_progress", running: true, last_activity_at: ts("07:00") }),
      makeTask("pinned", { status: "todo", starred: true }),
      makeTask("snoozed", { status: "in_review", remind_at: ts("15:00") }),
      makeTask("due", { status: "todo", remind_at: ts("11:30") }),
      makeTask("backlog", { status: "backlog" }),
      makeTask("settled-old", { status: "in_review", settled_at: ts("09:00") }),
      makeTask("settled-new", { status: "todo", settled_at: ts("11:50") }),
    ])
    expect(ids(b.pinned)).toEqual(["pinned"])
    expect(ids(b.inbox)).toEqual(["due", "attention", "review", "running", "todo"])
    expect(ids(b.snoozed)).toEqual(["snoozed"])
    expect(ids(b.backlog)).toEqual(["backlog"])
    expect(ids(b.settled)).toEqual(["settled-new", "settled-old"])
    expect(ids(b.active)).toEqual(["pinned", "due", "attention", "review", "running", "todo"])
  })

  it("sorts active threads purely by recent activity when sort is recent", () => {
    const b = part(
      [
        makeTask("older-attention", { status: "needs_attention", last_activity_at: ts("08:00") }),
        makeTask("newer-todo", { status: "todo", last_activity_at: ts("11:30") }),
      ],
      { sort: "recent" },
    )
    expect(ids(b.inbox)).toEqual(["newer-todo", "older-attention"])
  })

  it("filters by project, no-project scratch, and search text", () => {
    const tasks = [
      makeTask("a", { project_id: PROJ_A, title: "Fix login flow", branch: "fix/login" }),
      makeTask("b", { project_id: PROJ_B, title: "Upgrade parser" }),
      makeTask("s", { project_id: null, task_type: "scratch", title: "Quick scratch note" }),
    ]
    expect(ids(part(tasks, { projectFilter: `${HOST}:${PROJ_B}` }).active)).toEqual(["b"])
    expect(ids(part(tasks, { projectFilter: NO_PROJECT_FILTER }).active)).toEqual(["s"])
    expect(ids(part(tasks, { search: "beta" }).active)).toEqual(["b"])
  })

  it("scopes profileInboxTasks strictly to the active profile and excludes system/review sub-threads", () => {
    const tasks = [
      makeTask("normal"),
      makeTask("other-profile", { profile_id: ProfileId.make("prof-2"), project_id: PROJ_B }),
      makeTask("assistant", { task_type: "assistant" }),
      makeTask("pen", { task_type: "pen" }),
      makeTask("learning", { task_type: "learning" }),
      makeTask("review", { kind: "review", parent_id: TaskId.make("normal") }),
    ]
    expect(ids(profileInboxTasks(tasks, new Set([`${HOST}:${PROFILE}`])))).toEqual(["normal"])
  })

  it("computes per-profile unsettled active and attention counts excluding settled, snoozed, and backlog", () => {
    const tasks = [
      makeTask("p1-att", { status: "needs_attention" }),
      makeTask("p1-todo", { status: "todo" }),
      makeTask("p1-settled", { status: "needs_attention", settled_at: ts("11:00") }),
      makeTask("p1-backlog", { status: "backlog" }),
      makeTask("p1-snoozed", { status: "todo", remind_at: ts("15:00") }),
      makeTask("p2-open", { profile_id: ProfileId.make("prof-2"), status: "in_review" }),
    ]
    expect(inboxCountsByProfile(tasks, (t) => (t.profile_id === PROFILE ? "personal" : "work"), NOW)).toEqual({
      personal: { active: 2, attention: 1 },
      work: { active: 1, attention: 0 },
    })
  })

  it("picks the next or previous active thread when settling the open thread", () => {
    const active = [makeTask("t1"), makeTask("t2"), makeTask("t3")]
    expect([nextInboxTaskId(active, "t1"), nextInboxTaskId(active, "t2"), nextInboxTaskId(active, "t3"), nextInboxTaskId([makeTask("only")], "only")]).toEqual([
      "t2",
      "t3",
      "t2",
      null,
    ])
  })
})
