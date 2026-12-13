import { assert, describe, it } from "@effect/vitest"
import { Option, Result, Schema } from "effect"
import { AgentConfigId, ProfileId, ProjectId, RunId, TaskId, TaskPatch, Timestamp } from "@huntaway/contracts"
import type { Conflict, ExternalLink, Invalid, NewTask, Task } from "@huntaway/contracts"
import { task as row } from "../merge/tests/rows.ts"
import type { Actor } from "../platform/Changes.ts"
import { checkStartFrom, indexTasks, placeholderTitle, rfc3339Utc, validBranchName } from "./checks.ts"
import type { ProjectFacts } from "./checks.ts"
import { decideCreate, decideDeleted, decideUpdate, deriveColumns, heldReason } from "./decide.ts"
import type { CreateFacts, Decision, NewRow, Place, TaskColumns, UpdateFacts } from "./decide.ts"
import { deq, eq, isFalse, isNull, isTrue } from "./tests/helpers.ts"

const NOW = Timestamp.make("2026-11-12T10:00:00.000Z")
const EARLIER = Timestamp.make("2026-11-01T10:00:00.000Z")
const profile = ProfileId.make("p")
const projectId = ProjectId.make("pr")
const id = (s: string) => TaskId.make(s)
const configs = [AgentConfigId.make("c1"), AgentConfigId.make("c2")]
const p1 = { id: projectId, profile_id: profile, name: "Shop", key: "X", former_keys: ["OLD"], archived: false }
const project: ProjectFacts = { ...p1, base_branch: "main", use_worktrees: true, is_git: true, pr_preview_url: null }
const t1: Partial<Task> = { number: 1, key: "X-1", position: 1, title: "Fix it", description: "How", status: "todo" }
const t2: Partial<Task> = { ...t1, worktree_state: "none", branch: null, base_branch: null }
const task = (over: Partial<Task> = {}): Task => row("t1", { ...t2, ...over })
const f1 = { project, running: false, configs, tasks: [], gitWork: false, worktreeFolderExists: false }
const factsBase: UpdateFacts = { ...f1, startCommit: null, prApproval: { _tag: "NotRequired" }, endOfMergeQueue: 7 }
const facts = (over: Partial<UpdateFacts> = {}): UpdateFacts => ({ ...factsBase, ...over })
const user: Actor = { _tag: "User" }
const board: Actor = { _tag: "Board" }
const agent: Actor = { _tag: "Agent", task_id: id("other") }

const u = (patch: TaskPatch, before: Task = task(), f: Partial<UpdateFacts> = {}, actor: Actor = user) => decideUpdate(before, patch, facts(f), actor, NOW)
const ok = (r: Result.Result<Decision, Invalid | Conflict>): TaskColumns => (Result.isFailure(r) ? assert.fail(r.failure.message) : r.success.columns)
const invalid = <A>(r: Result.Result<A, Invalid | Conflict>, field: string, text = "") => {
  if (Result.isSuccess(r) || r.failure._tag !== "Invalid") assert.fail(`expected Invalid on ${field}`)
  eq(r.failure.field, field)
  assert.include(r.failure.reason, text)
}
const conflict = <A>(r: Result.Result<A, Invalid | Conflict>, reason: string, text = "") => {
  if (Result.isSuccess(r) || r.failure._tag !== "Conflict") assert.fail(`expected Conflict ${reason}`)
  eq(r.failure.reason, reason)
  assert.include(r.failure.detail, text)
}
const like = (t: Task, over: Partial<Task>): Task => Object.assign({}, t, over)
const after = (before: Task, columns: TaskColumns): Task => Object.assign({}, before, columns)
const m = (patch: TaskPatch, before: Task = task(), f: Partial<UpdateFacts> = {}, actor: Actor = user) => after(before, ok(u(patch, before, f, actor)))
const derive = (before: Task, columns: TaskColumns, template?: string) => after(before, deriveColumns(before, columns, NOW, template))
const link = (lid: string, title: string): ExternalLink => ({ provider: "asana", id: lid, url: `https://app.asana.com/0/1/${lid}`, title })
const req = (url: string | null, approved: boolean, error: string | null = null) => ({
  gitWork: true,
  prApproval: { _tag: "Required" as const, url, approved, error },
})
const pr = (n: number) => `https://github.com/o/web/pull/${n}`
const inProject = (over: Partial<ProjectFacts> = {}): Place => ({ _tag: "Project", project: Object.assign({}, project, over) })
const noMerge = { merging: false, remerge: false, merge_approval: null } as const
const held = (s: boolean): TaskColumns => ({ status: "needs_attention", attention_reason: heldReason("X-1", true, s), ...noMerge })
const c = (input: NewTask, place: Place = inProject(), f: Partial<CreateFacts> = {}) => decideCreate(input, { place, configs, tasks: [], ...f }, NOW)
const cr = (input: NewTask, place?: Place, f?: Partial<CreateFacts>): NewRow => {
  const r = c(input, place, f)
  return Result.isSuccess(r) ? r.success : assert.fail(r.failure.message)
}
const cc = (input: NewTask, place?: Place, f?: Partial<CreateFacts>) => cr(input, place, f).columns

describe("decideUpdate", () => {
  const work = { gitWork: true }

  it("checks field types, titles, links, URLs, reminders, labels, configs and dependencies", () => {
    const bads: ReadonlyArray<readonly [string, ReadonlyArray<unknown>]> = [
      ["title", [null, { a: 1 }, 7]],
      ["description", [42, ["x"]]],
      ["position", ["top", null]],
      ["use_worktree", ["yes", 1]],
      ["model", [3]],
      ["base_branch", [["main"]]],
      ["done_at", [null]],
      ["effort", [""]],
      ["external_links", ["x", [{ provider: "jira", id: "1", url: "https://x", title: "" }]]],
      ["labels", ["plan", ["poem"]]],
    ]
    for (const [k, vals] of bads)
      for (const v of vals) {
        const bad: unknown = { [k]: v }
        isTrue(Option.isNone(Schema.decodeUnknownOption(TaskPatch)(bad)), `${k}=${String(v)}`)
      }
    for (const title of ["", "  "]) invalid(u({ title }), "title", "non-empty")
    const valid = { position: 2.5, use_worktree: false, model: "haiku", base_branch: null }
    deq(ok(u(valid)), valid)
    const fixed = ok(u({ title: " Fixed ", description: null }))
    deq([fixed.title, fixed.description], ["Fixed", ""])
    deq(
      [ok(u({ title: "New" })).title_pinned, ok(u({ title: "New", title_pinned: false })).title_pinned, ok(u({ title: "Fix it" })).title_pinned],
      [true, false, undefined],
    )
    const set = (external_links: ReadonlyArray<ExternalLink> | null) => u({ external_links })
    deq(ok(set([link("1002", " Fix signup ")])).external_links, [link("1002", "Fix signup")])
    const deduped = ok(set([link("1002", "Fix signup"), link("2001", "Write docs"), link("1002", "again")])).external_links
    deq(
      deduped?.map((l) => l.id),
      ["1002", "2001"],
    )
    invalid(set([{ provider: "asana", id: "", url: "https://x", title: "" }]), "external_links", "need an id")
    invalid(set([{ provider: "asana", id: "1", url: "javascript:x", title: "" }]), "external_links", "http(s) url")
    invalid(set(Array.from({ length: 21 }, (_, i) => link(String(i), "t"))), "external_links", "at most 20")
    deq(ok(set(null)).external_links, [])
    invalid(u({ preview_url: "ftp://x" }), "preview_url", "http(s) URL")
    invalid(u({ pr_url: "github.com/o/r/pull/1" }), "pr_url", "http(s) URL")
    deq(
      [ok(u({ preview_url: " https://x.example.com/ " })).preview_url, ok(u({ preview_url: "" }, task({ preview_url: "https://x" }))).preview_url],
      ["https://x.example.com/", null],
    )
    const r = ok(u({ remind_at: "2030-01-02T09:00:00+13:00", reminder: " Check CI ", starred: true }))
    deq([r.remind_at, r.reminder, r.starred], ["2030-01-01T20:00:00.000Z", "Check CI", true])
    const reminded = task({ remind_at: Timestamp.make("2030-01-01T20:00:00.000Z"), reminder: "Check CI" })
    deq([ok(u({ remind_at: "" }, reminded)), ok(u({ reminder: "Look again" }, reminded))], [{ remind_at: null, reminder: null }, { reminder: "Look again" }])
    for (const remind_at of ["soon", "2030-02-30T00:00:00Z", "whenever"]) invalid(u({ remind_at }), "remind_at", "remind_at must be")
    invalid(u({ reminder: "No time" }), "reminder", "needs remind_at")
    invalid(u({ remind_at: "2030-01-01T00:00:00Z", reminder: "x".repeat(501) }), "reminder", "at most 500")
    deq(
      [ok(u({ labels: ["diagram", "plan"] })).labels, ok(u({ labels: ["artifact", "plan", "plan"] })).labels, ok(u({ labels: [] })).labels],
      [["plan", "diagram"], ["plan", "artifact"], []],
    )
    invalid(u({ labels: ["plan"] }, task({ kind: "review" })), "labels", "only a task")
    const c2 = AgentConfigId.make("c2")
    eq(ok(u({ claude_config_id: c2 })).claude_config_id, c2)
    conflict(u({ claude_config_id: c2 }, task({ session_id: "s" })), "has_session")
    conflict(u({ claude_config_id: c2 }, task(), { running: true }), "has_session")
    invalid(u({ claude_config_id: AgentConfigId.make("elsewhere") }), "claude_config_id", "one of the project's")
    const one = task({ id: id("one"), number: 1 })
    const two = task({ id: id("two"), number: 2, depends_on: [id("one")] })
    const tasks = [one, two, task({ id: id("three"), number: 3, depends_on: [id("two")] }), task({ id: id("other"), project_id: ProjectId.make("elsewhere") })]
    const deps = (t: Task, ids: ReadonlyArray<string>) => u({ depends_on: ids.map(id) }, t, { tasks })
    deq(ok(deps(two, ["one", "one"])).depends_on, [id("one")])
    for (const [t, ids, text] of [
      [two, ["two"], "itself"],
      [two, ["other"], "isn't a task in the same project"],
      [two, ["nope"], "no task nope"],
      [one, ["three"], "already depends on this task"],
    ] as const)
      invalid(deps(t, ids), "depends_on", text)
    invalid(u({ depends_on: [] }, task({ kind: "review" })), "depends_on", "only tasks")
    invalid(u({ depends_on: [id("one")] }, task({ project_id: null }), { project: null, tasks }), "depends_on", "only tasks in a project")
  })

  it("tracks resolution and done_at in UTC only for done tasks", () => {
    const done = task({ status: "done", resolution: "done", done_at: EARLIER })
    const cases: ReadonlyArray<readonly [string, Task, TaskPatch, Task["resolution"], Task["done_at"]]> = [
      ["default done", task(), { status: "done" }, "done", NOW],
      ["change resolution", done, { resolution: "wont_fix" }, "wont_fix", EARLIER],
      ["stay done", like(done, { resolution: "wont_fix" }), { status: "done", title: "x" }, "wont_fix", EARLIER],
      ["clear resolution", like(done, { resolution: "wont_fix" }), { resolution: null }, "done", EARLIER],
      ["leave done", like(done, { resolution: "not_done" }), { status: "todo" }, null, null],
      ["done as not_done", task(), { status: "done", resolution: "not_done" }, "not_done", NOW],
      ["done again", task({ status: "in_review" }), { status: "done" }, "done", NOW],
    ]
    for (const [what, before, patch, resolution, doneAt] of cases) {
      const t = m(patch, before, {}, board)
      deq([t.resolution, t.done_at], [resolution, doneAt], what)
    }
    invalid(u({ status: "in_review", resolution: "done" }), "resolution", "only be set on a done task")
    invalid(u({ resolution: "wont_fix" }), "resolution", "only be set on a done task")
    invalid(u({ done_at: "2026-01-01T00:00:00Z" }), "done_at", "only be set on a done task")
    invalid(u({ status: "done", done_at: "yesterday" }), "done_at", "RFC 3339")
    eq(m({ status: "todo" }).done_at, null)
    const doneAt = m({ status: "done", done_at: "2026-01-01T13:00:00+13:00" })
    eq(doneAt.done_at, "2026-01-01T00:00:00.000Z")
    eq(m({ done_at: "2026-02-01T00:00:00Z" }, doneAt).done_at, "2026-02-01T00:00:00.000Z")
    invalid(u({ status: "in_review", done_at: "2026-02-01T00:00:00Z" }, doneAt), "done_at", "only be set on a done task")
    eq(m({ status: "in_review" }, doneAt).done_at, null)
  })

  it("handles column transitions, merge queue, review_unread, settled_at, agent_wait, PR approval, todos and lasting threads", () => {
    const asking = task({ status: "needs_attention", attention_reason: "Approve Bash?" })
    eq(ok(u({ status: "in_progress" }, asking)).attention_reason, null)
    assert.isUndefined(ok(u({ title: "x" }, asking)).attention_reason)
    const queued = task({ status: "in_progress", waiting: true })
    eq(ok(u({ status: "todo" }, queued)).waiting, false)
    assert.isUndefined(ok(u({ status: "in_progress" }, queued)).waiting)
    const t = m({ status: "ready_for_merge" }, task({ status: "in_review", merge_approval: "pending", stack_run: "run" }), work)
    deq([t.status, t.merging, t.merge_approval, t.stack_run, t.position], ["ready_for_merge", true, null, null, 7])
    eq(m({ status: "ready_for_merge", position: 0.5 }, task(), work).position, 0.5)
    eq(m({ status: "ready_for_merge" }, task({ merge_approval: "approved" }), work).merge_approval, "approved")
    assert.isUndefined(ok(u({ status: "ready_for_merge" }, task({ status: "ready_for_merge", merging: true }), work)).merging)
    assert.isUndefined(ok(u({ status: "ready_for_merge" }, task({ kind: "review" }), work)).merging)
    conflict(u({ status: "ready_for_merge" }, task(), { ...work, running: true }), "agent_running", "still running")
    conflict(u({ status: "ready_for_merge" }, task({ running: true }), work), "agent_running")
    const working = task({ status: "in_progress" })
    isTrue(derive(working, { status: "in_review" }).review_unread ?? false)
    isTrue(m({ status: "in_review" }, working, {}, agent).review_unread ?? false)
    isFalse(m({ status: "in_review" }, working).review_unread ?? true)
    const unread = task({ status: "in_review", review_unread: true })
    isFalse(m({ review_unread: false }, unread).review_unread ?? true)
    isTrue(m({ title: "x" }, unread, {}, agent).review_unread ?? false)
    isTrue(m({ status: "in_review" }, unread, {}, agent).review_unread ?? false)
    const back0 = m({ status: "in_progress" }, unread)
    isFalse(back0.review_unread ?? true)
    isTrue(derive(back0, { status: "in_review" }).review_unread ?? false)
    const wait = { reason: null, since: EARLIER, until: NOW, tasks: [], call_id: "c", run_id: RunId.make("r") }
    deq(ok(u({ status: "in_review" }, task({ agent_wait: wait }))).agent_wait, { ...wait, moved_to: "in_review" })
    assert.isUndefined(ok(u({ status: "todo" }, task({ agent_wait: wait }))).agent_wait)
    const inReview = task({ status: "in_review", settled_at: null })
    const settled = m({ settled: true }, inReview)
    deq([settled.settled_at, settled.status], [NOW, "in_review"])
    deq(ok(u({ settled: true }, settled)), {})
    const [attn, movedDone, doneUnsettled] = [m({ status: "needs_attention" }, settled), m({ status: "done" }, settled), m({ status: "done" }, inReview)]
    deq(
      [attn.status, attn.settled_at, movedDone.status, movedDone.settled_at, doneUnsettled.status, doneUnsettled.settled_at],
      ["needs_attention", NOW, "done", NOW, "done", null],
    )
    const sr = task({ status: "in_progress", running: true, settled_at: NOW })
    for (const [b, cols] of [
      [settled, { status: "needs_attention", attention_reason: "PR closed unmerged" }],
      [attn, { attention_reason: "New conflict" }],
      [settled, { running: true }],
      [sr, { running: false, status: "in_review" }],
    ] as ReadonlyArray<readonly [Task, TaskColumns]>)
      isNull(derive(b, cols).settled_at)
    eq(derive(settled, { running: true, settled_at: NOW }).settled_at, NOW)
    eq(derive(sr, { running: false, settled_at: NOW }).settled_at, NOW)
    isNull(m({ status: "needs_attention" }, settled, {}, agent).settled_at)
    eq(m({ status: "needs_attention", settled: true }, inReview).settled_at, NOW)
    const restored = m({ settled: false }, movedDone)
    deq([restored.settled_at, restored.status], [null, "done"])
    const noMergeCases: ReadonlyArray<readonly [string, Task, Partial<UpdateFacts>, string]> = [
      ["no changes", task(), {}, "the task has no changes"],
      ["not git", task(), { gitWork: true, project: { ...project, is_git: false } }, "the task has no changes"],
      ["scratch", task({ task_type: "scratch", use_worktree: false }), work, "a scratch task has no repository"],
      ["docs only", task({ work_dir: "documents/t1", labels: ["plan"], use_worktree: false }), work, "the board keeps the task's documents"],
      ["group", task({ project_id: null, group_name: "Shop", use_worktree: false }), { ...work, project: null }, "the task has no changes"],
    ]
    for (const [what, before, f, why] of noMergeCases) {
      const r = u({ status: "ready_for_merge", position: 3 }, before, f)
      const x = after(before, ok(r))
      deq([x.status, x.merging, x.resolution, x.position], ["done", false, "done", before.position], what)
      deq(Result.isSuccess(r) ? r.success.notes : [], [`Nothing to merge (${why}), so it's done`], what)
    }
    const incoming = task({ id: id("a"), number: 2, merges_into: id("t1") })
    eq(m({ status: "ready_for_merge" }, task(), { tasks: [incoming] }).status, "ready_for_merge")
    eq(m({ status: "ready_for_merge" }, task(), { tasks: [like(incoming, { task_type: "scratch" })] }).status, "done")
    const merging = task({ status: "ready_for_merge", merging: true, merge_approval: "approved", stack_run: "run" })
    const waiting = m({ status: "needs_attention" }, merging)
    deq([waiting.merging, waiting.merge_approval, waiting.stack_run], [true, "approved", "run"])
    const back = m({ status: "in_review" }, merging)
    deq([back.merging, back.merge_approval, back.stack_run], [false, null, null])
    const out = m({ status: "in_progress", remerge: true }, merging, { running: true }, agent)
    deq([out.status, out.merging, out.remerge, out.merge_approval], ["in_progress", false, true, "approved"])
    const reviewed = m({ status: "in_review" }, out)
    deq([reviewed.remerge, reviewed.merge_approval], [false, null])
    invalid(u({ status: "in_progress", remerge: true }, task(), { running: true }), "remerge", "while its agent is merging it")
    invalid(u({ status: "in_progress", remerge: true }, merging), "remerge", "while its agent is merging it")
    invalid(u({ status: "needs_attention", remerge: true }, merging, { running: true }), "remerge", "with status in_progress")
    invalid(u({ status: "in_progress", remerge: true }, like(merging, { merge_approval: "pending" }), { running: true }), "remerge", "approved yet")
    const url = "https://github.com/o/r/pull/1"
    const prTask = task({ pr_url: url })
    conflict(u({ status: "ready_for_merge" }, prTask, req(url, false)), "pr_not_approved", "no approving review")
    eq(m({ status: "ready_for_merge" }, prTask, req(url, true)).status, "ready_for_merge")
    conflict(u({ status: "ready_for_merge", pr_url: null }, prTask, req(null, false, "the task has no pull request")), "pr_not_approved", "no pull request")
    conflict(u({ status: "ready_for_merge" }, task({ pr_url: "https://github.com/o/r/pull/2" }), req(url, true)), "changed_meanwhile")
    eq(m({ status: "ready_for_merge" }, prTask, { ...req(url, false), gitWork: false }).status, "done")
    const doneTodo = { text: "Write it", status: "completed" as const }
    const busy = task({ status: "in_progress", todos: [doneTodo, { text: "Test it", status: "in_progress" }] })
    conflict(u({ status: "in_review" }, busy), "todos_unfinished", "1 unfinished item")
    conflict(u({ status: "in_review" }, busy), "todos_unfinished", "- [in progress] Test it")
    eq(m({ status: "in_review", todos_override: true }, busy).status, "in_review")
    eq(m({ status: "needs_attention" }, busy).status, "needs_attention")
    conflict(u({ status: "in_review", todos_override: true }, busy, {}, agent), "todos_unfinished", "send_to_task")
    eq(m({ status: "in_review" }, busy, {}, board).status, "in_review")
    eq(m({ status: "in_review" }, like(busy, { todos: [doneTodo] })).status, "in_review")
    for (const [task_type, text] of [
      ["assistant", "the assistant can't go to review"],
      ["pens", "the pens thread can't go to review"],
      ["pen", "a pen's thread can't go to review"],
    ] as const) {
      const thread = task({ project_id: null, task_type, use_worktree: false })
      for (const status of ["in_review", "ready_for_merge", "done", "backlog"] as const) invalid(u({ status }, thread, { project: null }), "status", text)
      eq(m({ status: "in_progress" }, thread, { project: null }).status, "in_progress")
    }
    eq(m({ status: "done" }, task({ project_id: null, task_type: "routine" }), { project: null }).status, "done")
  })

  it("guards worktree settings, base_branch and start_from", () => {
    const made = task({ worktree_state: "ready", worktree_path: "/w", branch: "ia/x-1" })
    for (const patch of [{ use_worktree: false }, { base_branch: "dev" }, { start_from: "branch:dev" }]) conflict(u(patch, made), "worktree_made")
    const failed = task({ worktree_state: "error", worktree_error: "no such branch", worktree_path: "/w" })
    deq(ok(u({ base_branch: "dev" }, failed)), { base_branch: "dev", worktree_state: "none", worktree_error: null })
    conflict(u({ base_branch: "dev" }, failed, { worktreeFolderExists: true }), "worktree_made")
    conflict(u({ base_branch: "dev" }, like(failed, { branch: "ia/x-1" })), "worktree_made")
    invalid(u({ base_branch: "bad..name" }), "base_branch", "valid branch name")
    eq(ok(u({ base_branch: " dev " })).base_branch, "dev")
    eq(ok(u({ base_branch: "" })).base_branch, null)
    invalid(u({ start_from: "branch:dev", base_branch: "main" }), "start_from", "not both")
    deq(ok(u({ start_from: "branch:dev" })), { start_from: { type: "branch", branch: "dev" }, base_branch: null })
    const started = task({ start_from: { type: "branch", branch: "dev" } })
    deq(ok(u({ base_branch: "main" }, started)), { base_branch: "main", start_from: null })
    invalid(u({ start_from: "branch:dev" }, task({ use_worktree: false })), "start_from", "with a worktree")
    invalid(u({ start_from: "branch:dev" }, task({ project_id: null }), { project: null }), "start_from", "in a project")
    conflict(u({ start_from: "branch:main" }, like(started, { branch: "ia/x-1", worktree_state: "error" })), "worktree_made", "exists already")
    invalid(u({ use_worktree: true }, task({ project_id: null, use_worktree: false }), { project: null }), "use_worktree", "without a project")
    invalid(u({ use_worktree: true }, task({ task_type: "scratch", use_worktree: false })), "use_worktree", "scratch")
    invalid(u({ use_worktree: true }, task({ work_dir: "documents/t1", use_worktree: false })), "use_worktree", "documents")
  })
})

describe("start_from and merges_into", () => {
  it("parses and validates start_from", () => {
    const me = task()
    const tasks = indexTasks([
      me,
      task({ id: id("target"), number: 2, key: "X-2" }),
      task({ id: id("scratch"), number: 3, task_type: "scratch", use_worktree: false }),
      task({ id: id("far"), project_id: ProjectId.make("elsewhere") }),
      task({ id: id("above"), number: 4, start_from: { type: "task", task_id: id("t1") } }),
    ])
    const start = (given: Parameters<typeof checkStartFrom>[3], taskId: TaskId | null = me.id) => checkStartFrom(tasks, project, taskId, given)
    const valid: ReadonlyArray<readonly [ReadonlyArray<string | null>, unknown]> = [
      [["task:X-2", "X-2", "old-2", "target"], { type: "task", task_id: "target" }],
      [["branch:feature", "feature"], { type: "branch", branch: "feature" }],
      [["origin/feature"], { type: "branch", branch: "origin/feature" }],
      [["pr:12", "#12"], { type: "pull_request", number: 12 }],
      [["https://github.com/o/r/pull/12/files"], { type: "pull_request", number: 12, repo: "o/r" }],
      [["commit:ABCDEF1"], { type: "commit", commit: "abcdef1" }],
      [["abcdef1234"], { type: "commit", commit: "abcdef1234" }],
      [["  ", null], null],
    ]
    for (const [givens, want] of valid)
      for (const given of givens) {
        const r = start(given)
        deq(Result.isSuccess(r) ? r.success : r.failure.reason, want, String(given))
      }
    const bads: ReadonlyArray<readonly [Parameters<typeof checkStartFrom>[3], string]> = [
      ["bad..branch", "isn't a valid branch name"],
      ["task:X-99", "no task X-99 in Shop"],
      ["pr:x", "isn't a pull request's number"],
      ["commit:xyz", "isn't a commit's SHA"],
      [{ type: "pull_request", number: 0 }, "starts at 1"],
      ["t1", "can't start from itself"],
      ["X-3", "no branch of its own"],
      [{ type: "task", task_id: id("far") }, "isn't a task in the same project"],
      [{ type: "task", task_id: id("gone") }, "no task gone"],
      [{ type: "task", task_id: id("above") }, "needs this task's worktree first"],
    ]
    for (const [given, text] of bads) invalid(start(given), "start_from", text)
    isTrue(Result.isSuccess(start({ type: "task", task_id: id("above") }, null)))
  })

  it("checks merges_into on create/update, follows target before branch, and locks start once branched", () => {
    const target = task({ id: id("target"), number: 1, key: "X-1", branch: "ia/x-1-target" })
    const a = task({ id: id("a"), number: 2, key: "X-2" })
    const tasks = [
      target,
      a,
      task({ id: id("scratch"), number: 3, task_type: "scratch", use_worktree: false }),
      task({ id: id("done"), number: 4, status: "done", resolution: "done" }),
    ]
    const create = (input: Partial<NewTask>) => c({ title: "A", ...input }, inProject(), { configs: [], tasks })
    const made = (input: Partial<NewTask>) => cc({ title: "A", ...input }, inProject(), { configs: [], tasks })
    const x = made({ merges_into: "X-1" })
    deq([x.merges_into, x.start_from], [target.id, { type: "task", task_id: target.id }])
    deq(made({ merges_into: "target", start_from: "master" }).start_from, { type: "branch", branch: "master" })
    for (const [input, text] of [
      [{ merges_into: "scratch" }, "no branch of its own"],
      [{ task_type: "scratch" as const, merges_into: "X-1" }, "with a worktree"],
      [{ merges_into: "X-99" }, "no task X-99"],
      [{ merges_into: "done" }, "done already"],
    ] as const)
      invalid(create(input), "merges_into", text)
    invalid(u({ merges_into: "a" }, a, { tasks }), "merges_into", "can't merge into itself")
    const into = like(a, { merges_into: target.id, start_from: { type: "task", task_id: target.id } })
    invalid(u({ merges_into: "X-2" }, target, { tasks: [target, into] }), "merges_into", "merges into this task already")
    deq(ok(u({ merges_into: null }, into, { tasks })), { merges_into: null, start_from: null, base_branch: null })
    deq(ok(u({ merges_into: "X-1" }, a, { tasks })), { merges_into: target.id, start_from: { type: "task", task_id: target.id }, base_branch: null })
    deq(ok(u({ merges_into: "X-1" }, into, { tasks })), {})
    const two = task({ id: id("two"), number: 5, key: "X-5", branch: "ia/x-5-two" })
    const branched = like(into, { branch: "ia/x-2-a", base_branch: target.branch, worktree_state: "ready" })
    deq(ok(u({ merges_into: "X-5" }, branched, { tasks: [...tasks, two], startCommit: "abc1234" })), {
      merges_into: two.id,
      start_from: { type: "commit", commit: "abc1234" },
      base_branch: two.branch,
    })
    eq(ok(u({ merges_into: "" }, branched, { tasks })).base_branch, null)
    conflict(u({ merges_into: "X-5" }, like(branched, { merging: true }), { tasks: [...tasks, two] }), "merging", "is merging")
    invalid(u({ merges_into: "X-1" }, like(a, { status: "done" }), { tasks }), "merges_into", "the task is done")
    invalid(u({ merges_into: "X-1" }, a, { tasks, project: null }), "merges_into", "for a task in a project")
    invalid(u({ merges_into: "X-1" }, like(a, { use_worktree: false }), { tasks }), "merges_into", "with a worktree")
  })
})

describe("deriveColumns, decideCreate, decideDeleted and checks", () => {
  it("derives coupled columns and PR preview URLs", () => {
    const merging = task({ status: "ready_for_merge", merging: true, stack_run: "run", merge_approval: "approved", restack: "due" })
    const stepped = like(merging, { remerge: true, merging: false, status: "in_progress" })
    const base = { resolution: null, done_at: null }
    const drop = { ...base, stack_run: null }
    const doneBase = { status: "done" as const, merging: false, done_at: NOW, restack: null, merge_approval: null }
    for (const [what, before, columns, want] of [
      ["merged", merging, { status: "done", merging: false }, { ...doneBase, resolution: "done" }],
      ["closed", merging, { status: "done", resolution: "wont_fix", merging: false }, { ...doneBase, resolution: "wont_fix", stack_run: null }],
      ["waiting", merging, { status: "needs_attention" }, { status: "needs_attention", ...base }],
      ["stepped out", stepped, { status: "needs_attention" }, { status: "needs_attention", ...drop }],
      ["moved on", stepped, { status: "in_review" }, { status: "in_review", ...drop, remerge: false, merge_approval: null, review_unread: true }],
      ["other", task(), { title: "x" }, { title: "x" }],
    ] as ReadonlyArray<readonly [string, Task, TaskColumns, TaskColumns]>)
      deq(deriveColumns(before, columns, NOW), want, what)
    const follow = (before: Task, columns: TaskColumns) => derive(before, columns, "https://pr{pr}.example.com/b").preview_url
    eq(follow(task(), { pr_url: pr(7) }), "https://pr7.example.com/b")
    eq(follow(task({ pr_url: pr(7), preview_url: "https://pr7.example.com/b" }), { pr_url: pr(8) }), "https://pr8.example.com/b")
    eq(follow(task({ pr_url: pr(8), preview_url: "https://pr8.example.com/b" }), { pr_url: null }), null)
    eq(follow(task({ pr_url: pr(5), preview_url: "https://staging.example.com/" }), { pr_url: pr(10) }), "https://staging.example.com/")
    eq(follow(task(), { pr_url: pr(11), preview_url: "https://mine.example.com/" }), "https://mine.example.com/")
    eq(derive(task(), { pr_url: pr(7) }).preview_url, null)
  })

  it("decides create for project, scratch and group tasks", () => {
    const scratch: Place = { _tag: "Scratch", profile_id: profile }
    const group = (name: string, projects = 1): Place => ({ _tag: "Group", profile_id: profile, group: name, projects })
    const wt = [
      cc({ title: "before" }, inProject({ is_git: false })),
      cc({ title: "after" }),
      cc({ title: "off" }, inProject({ use_worktrees: false })),
      cc({ title: "asked", use_worktree: false }),
    ]
    deq(
      wt.map((x) => x.use_worktree),
      [false, true, false, false],
    )
    invalid(c({}), "title", "title or description is required")
    invalid(c({ title: "  ", description: " " }), "title", "required")
    const described = cr({ description: "Fix the login page\nIt 500s" })
    deq([described.columns.title, described.generateTitle], ["Fix the login page", true])
    deq([cc({ title: " Titled ", description: "x" }).title, cr({ title: "Titled" }).generateTitle], ["Titled", false])
    conflict(c({ title: "x" }, inProject({ archived: true })), "archived", 'the project "Shop" is archived')
    const done = cc({ title: "x", status: "done" })
    deq([done.resolution, done.done_at, cc({ title: "x", status: "done", resolution: "wont_fix" }).resolution], ["done", NOW, "wont_fix"])
    invalid(c({ title: "x", resolution: "done" }), "resolution", "only be set on a done task")
    const plain = cc({ title: "x" })
    deq([plain.status, plain.resolution, plain.claude_config_id, plain.output_style], ["todo", null, "c1", null])
    eq(cc({ title: "x", claude_config_id: AgentConfigId.make("c2") }).claude_config_id, "c2")
    eq(cc({ title: "x" }, inProject(), { configs: [] }).claude_config_id, null)
    invalid(c({ title: "x", claude_config_id: AgentConfigId.make("c9") }), "claude_config_id", "one of the project's")
    deq([cc({ title: "x", output_style: " Explanatory " }).output_style, cc({ title: "x", output_style: " " }).output_style], ["Explanatory", null])
    deq(cc({ title: "Fix it", external_links: [link("1002", " Fix signup ")] }).external_links, [link("1002", "Fix signup")])
    deq(cc({ title: "Plain" }).external_links, [])
    const dep = task({ id: id("dep") })
    deq(cc({ title: "x", depends_on: [dep.id, dep.id] }, inProject(), { tasks: [dep] }).depends_on, [id("dep")])
    invalid(c({ title: "x", depends_on: [id("nope")] }), "depends_on", "no task nope")
    const s = cr({}, scratch)
    deq([s.columns.title, s.family, s.project_id, s.columns.task_type, s.columns.use_worktree], ["New scratch task", "scratch", null, "scratch", false])
    deq(cc({ title: "Notes", labels: ["plan"] }, scratch).labels, ["plan"])
    invalid(c({ use_worktree: true }, scratch), "use_worktree", "can't have a worktree")
    invalid(c({ depends_on: [id("x")] }, scratch), "use_worktree", "dependencies")
    const ps = cr({ title: "Look", task_type: "scratch", use_worktree: true })
    deq([ps.family, ps.project_id, ps.columns.task_type, ps.columns.use_worktree], ["project", projectId, "scratch", false])
    const g = cr({ title: "Plan", labels: ["diagram"], group: "Shop" }, group(" Shop "))
    deq([g.family, g.columns.group_name, g.columns.labels, g.columns.task_type], ["group", "Shop", ["diagram"], undefined])
    invalid(c({ title: "Plan" }, group("Shop", 0)), "group", "a group of the profile's projects")
    invalid(c({ title: "Plan" }, group(" ")), "group", "a group of the profile's projects")
    invalid(c({ title: "Plan", task_type: "scratch" }, group("Shop")), "task_type", "scratch")
    invalid(c({ title: "Plan", depends_on: [id("x")] }, group("Shop")), "depends_on", "dependencies")
    invalid(c({}, group("Shop")), "title", "required")
    const fo = [
      cc({ title: "Look", fanout_id: "f-1" }),
      cc({ title: "Ask", fanout_id: "f_2" }, scratch),
      cc({ title: "Plan", fanout_id: "f-3" }, group("Shop")),
      cc({ title: "Alone", fanout_id: " " }),
    ]
    deq(
      fo.map((x) => x.fanout_id),
      ["f-1", "f_2", "f-3", null],
    )
    for (const bad of ["a b", "x/y", "z".repeat(65)])
      for (const place of [inProject(), scratch, group("Shop")]) invalid(c({ title: "Look", fanout_id: bad }, place), "fanout_id", "up to 64")
  })

  it("handles decideDeleted and pure checks", () => {
    const gone = task({ id: id("gone"), key: "X-1", branch: "ia/x-1" })
    const dependant = task({ id: id("d"), depends_on: [id("gone"), id("other")] })
    deq(decideDeleted(gone, [gone, dependant]), [{ id: id("d"), columns: { depends_on: [id("other")] } }])
    const rows = [
      gone,
      task({ id: id("a"), merges_into: gone.id, status: "in_review", merging: true, merge_approval: "pending" }),
      task({ id: id("m"), merges_into: gone.id, status: "done", resolution: "done" }),
      task({ id: id("b"), merges_into: id("m") }),
      task({ id: id("r"), merges_into: gone.id, running: true }),
      task({ id: id("c"), merges_into: gone.id, status: "done", resolution: "wont_fix" }),
      task({ id: id("l"), start_from: { type: "task", task_id: gone.id } }),
    ]
    const flagged = new Map(decideDeleted(gone, rows).map((d) => [d.id, d.columns]))
    deq([...flagged.keys()].toSorted(), ["a", "b", "l"])
    deq(flagged.get(id("a")), held(false))
    deq(flagged.get(id("l")), held(true))
    eq(heldReason("X-1", true, false), "X-1, which this task merges into, was deleted: choose where it merges now")
    const outer = task({ id: id("outer"), branch: "ia/x-9-outer" })
    const merged = like(gone, { status: "done", resolution: "done", merges_into: outer.id, base_branch: outer.branch })
    const a = task({ id: id("a"), merges_into: gone.id, status: "in_review", branch: "ia/x-2-a", base_branch: "ia/x-1" })
    const b = task({ id: id("b"), merges_into: gone.id, status: "in_review", branch: "ia/x-3-b", base_branch: "master" })
    const changed = new Map(decideDeleted(merged, [merged, outer, a, b]).map((d) => [d.id, d.columns]))
    deq(changed.get(id("a")), { merges_into: outer.id, base_branch: outer.branch })
    deq(changed.get(id("b")), { merges_into: outer.id })
    for (const [given, want] of [
      ["2026-01-01T13:00:00+13:00", "2026-01-01T00:00:00.000Z"],
      ["2026-02-01T00:00:00Z", "2026-02-01T00:00:00.000Z"],
      ["2024-02-29T12:30:15.5-02:30", "2024-02-29T15:00:15.500Z"],
    ] as const)
      eq(rfc3339Utc(given), want, given)
    for (const bad of ["2026-02-29T00:00:00Z", "2026-01-01", "yesterday", "2026-01-01T24:00:00Z"]) isNull(rfc3339Utc(bad), bad)
    for (const name of ["main", "feature/x", "ia/he-3-port", "origin/feature", "v1.2"]) isTrue(validBranchName(name), name)
    for (const name of ["", "-x", "a..b", "a b", "a~b", "a:b", "x/", "x.", "x.lock", ".x", "a//b", "@", "a@{b", "a\\b"]) isFalse(validBranchName(name), name)
    for (const [description, want] of [
      ["Fix the login page\nIt 500s", "Fix the login page"],
      ["\n\n## Heading\nbody", "Heading"],
      ["Attached files:\n- /tmp/a/shot.png", "Attached shot.png"],
      ["Attached files:\n- /tmp/a/shot.png\n- b.txt\n- c.txt", "Attached shot.png and 2 more"],
      ["word ".repeat(20), `${"word ".repeat(12).trimEnd()}…`],
    ] as const)
      eq(placeholderTitle(description), want)
  })
})
