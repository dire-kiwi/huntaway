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
  last_activity_at: Timestamp.make("2026-12-10T10:00:00.000Z"),
  updated_at: Timestamp.make("2026-12-10T10:00:00.000Z"),
  ...overrides,
})

describe("inboxModel", () => {
  const projects: ReadonlyArray<InboxProject> = [
    { id: PROJ_A, name: "Alpha" },
    { id: PROJ_B, name: "Beta" },
  ]
  const projectOf = (t: InboxTask) => projects.find((p) => p.id === t.project_id)

  it("partitions threads into pinned, inbox, snoozed, backlog, and settled", () => {
    const tasks = [
      makeTask("todo", { status: "todo", last_activity_at: Timestamp.make("2026-12-10T11:00:00.000Z") }),
      makeTask("attention", { status: "needs_attention", last_activity_at: Timestamp.make("2026-12-10T08:00:00.000Z") }),
      makeTask("review", { status: "in_review", review_unread: true, last_activity_at: Timestamp.make("2026-12-10T09:00:00.000Z") }),
      makeTask("running", { status: "in_progress", running: true, last_activity_at: Timestamp.make("2026-12-10T07:00:00.000Z") }),
      makeTask("pinned", { status: "todo", starred: true }),
      makeTask("snoozed", { status: "in_review", remind_at: Timestamp.make("2026-12-10T15:00:00.000Z") }),
      makeTask("due", { status: "todo", remind_at: Timestamp.make("2026-12-10T11:30:00.000Z") }),
      makeTask("backlog", { status: "backlog" }),
      makeTask("settled-old", { status: "in_review", settled_at: Timestamp.make("2026-12-10T09:00:00.000Z") }),
      makeTask("settled-new", { status: "todo", settled_at: Timestamp.make("2026-12-10T11:50:00.000Z") }),
    ]

    const b = partitionInbox(tasks, { now: NOW, sort: "priority", projectFilter: null, search: "", projectOf })

    expect(b.pinned.map((t) => t.id)).toEqual(["pinned"])
    // Priority order: due/needs_attention (newest first), then unread review, then running, then todo
    expect(b.inbox.map((t) => t.id)).toEqual(["due", "attention", "review", "running", "todo"])
    expect(b.snoozed.map((t) => t.id)).toEqual(["snoozed"])
    expect(b.backlog.map((t) => t.id)).toEqual(["backlog"])
    expect(b.settled.map((t) => t.id)).toEqual(["settled-new", "settled-old"])
    expect(b.active.map((t) => t.id)).toEqual(["pinned", "due", "attention", "review", "running", "todo"])
  })

  it("sorts active threads purely by recent activity when sort is recent", () => {
    const tasks = [
      makeTask("older-attention", { status: "needs_attention", last_activity_at: Timestamp.make("2026-12-10T08:00:00.000Z") }),
      makeTask("newer-todo", { status: "todo", last_activity_at: Timestamp.make("2026-12-10T11:30:00.000Z") }),
    ]
    const b = partitionInbox(tasks, { now: NOW, sort: "recent", projectFilter: null, search: "", projectOf })
    expect(b.inbox.map((t) => t.id)).toEqual(["newer-todo", "older-attention"])
  })

  it("filters by project, no-project scratch, and search text", () => {
    const tasks = [
      makeTask("a", { project_id: PROJ_A, title: "Fix login flow", branch: "fix/login" }),
      makeTask("b", { project_id: PROJ_B, title: "Upgrade parser" }),
      makeTask("s", { project_id: null, task_type: "scratch", title: "Quick scratch note" }),
    ]

    const onlyB = partitionInbox(tasks, {
      now: NOW,
      sort: "priority",
      projectFilter: `${HOST}:${PROJ_B}`,
      search: "",
      projectOf,
    })
    expect(onlyB.active.map((t) => t.id)).toEqual(["b"])

    const onlyScratch = partitionInbox(tasks, {
      now: NOW,
      sort: "priority",
      projectFilter: NO_PROJECT_FILTER,
      search: "",
      projectOf,
    })
    expect(onlyScratch.active.map((t) => t.id)).toEqual(["s"])

    const bySearch = partitionInbox(tasks, {
      now: NOW,
      sort: "priority",
      projectFilter: null,
      search: "beta",
      projectOf,
    })
    expect(bySearch.active.map((t) => t.id)).toEqual(["b"])
  })

  it("scopes profileInboxTasks strictly to the active profile and excludes system/review sub-threads", () => {
    const otherProfile = ProfileId.make("prof-2")
    const tasks = [
      makeTask("normal"),
      makeTask("other-profile", { profile_id: otherProfile, project_id: PROJ_B }),
      makeTask("assistant", { task_type: "assistant" }),
      makeTask("pen", { task_type: "pen" }),
      makeTask("learning", { task_type: "learning" }),
      makeTask("review", { kind: "review", parent_id: TaskId.make("normal") }),
    ]
    const scoped = profileInboxTasks(tasks, new Set([`${HOST}:${PROFILE}`]))
    expect(scoped.map((t) => t.id)).toEqual(["normal"])
  })

  it("computes per-profile unsettled active and attention counts excluding settled, snoozed, and backlog", () => {
    const otherProfile = ProfileId.make("prof-2")
    const tasks = [
      makeTask("p1-att", { status: "needs_attention" }),
      makeTask("p1-todo", { status: "todo" }),
      makeTask("p1-settled", { status: "needs_attention", settled_at: Timestamp.make("2026-12-10T11:00:00.000Z") }),
      makeTask("p1-backlog", { status: "backlog" }),
      makeTask("p1-snoozed", { status: "todo", remind_at: Timestamp.make("2026-12-10T15:00:00.000Z") }),
      makeTask("p2-open", { profile_id: otherProfile, status: "in_review" }),
    ]
    expect(inboxCountsByProfile(tasks, (t) => (t.profile_id === PROFILE ? "personal" : "work"), NOW)).toEqual({
      personal: { active: 2, attention: 1 },
      work: { active: 1, attention: 0 },
    })
  })

  it("picks the next or previous active thread when settling the open thread", () => {
    const active = [makeTask("t1"), makeTask("t2"), makeTask("t3")]
    expect(nextInboxTaskId(active, "t1")).toBe("t2")
    expect(nextInboxTaskId(active, "t2")).toBe("t3")
    expect(nextInboxTaskId(active, "t3")).toBe("t2")
    expect(nextInboxTaskId([makeTask("only")], "only")).toBeNull()
  })
})
