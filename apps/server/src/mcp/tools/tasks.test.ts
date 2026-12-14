import { assert, describe, it } from "@effect/vitest"
import { DateTime, Effect, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { Timestamp } from "@huntaway/contracts"
import { gitRepo, TestMcp } from "@huntaway/testing"
import { toJson } from "../../platform/columns.ts"
import { Projects } from "../../projects/Projects.ts"
import { BAD_REMIND_AT, reminderTime } from "../../tasks/reminders.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { Threads } from "../../threads/Threads.ts"
import { McpServers } from "../McpServers.ts"
import { overview, TASK_FIELD_DEFAULT_LIMIT, TASK_FIELD_MAX_LIMIT } from "./taskJson.ts"
import {
  agentOf,
  agentOn,
  at,
  boardSetup,
  bound,
  byText,
  call,
  deep,
  eq,
  err,
  grant,
  idOf,
  inc,
  keys,
  list,
  ok,
  pick,
  profile,
  project,
  setTask,
  str,
  task,
} from "./tests/board.ts"

const chars = (s: string) => Array.from(s).length
const AT = "2026-11-12T00:00:00.000Z"
const words = (s: string) => s.trim().split(/\s+/)
const Titles = Schema.fromJsonString(Schema.Array(Schema.Struct({ title: Schema.String })))
type McpEnv = Layer.Success<ReturnType<typeof TestMcp>> | Scope.Scope
type BoardCtx = Effect.Success<ReturnType<typeof boardSetup>>
const tBoard = <E>(name: string, fn: (ctx: BoardCtx) => Effect.Effect<void, E, McpEnv>, key = "KIW", proj = "kiwicd") =>
  it.effect(name, () => Effect.flatMap(boardSetup(key, proj), fn).pipe(Effect.scoped, Effect.provide(TestMcp())))

describe("task tools", () => {
  tBoard(
    "large task fields are summarized, paginated, and validated",
    Effect.fnUntraced(function* ({ proj: ia, me, m }) {
      const t = yield* task(ia, "A large task")
      const [description, message] = ["A lengthy description\n".repeat(5000), 'Latest reply: ā🙂\n"quoted"\\\t'.repeat(4000)]
      const review = {
        thread_id: t.id,
        state: "issues",
        head: null,
        summary: "Review\n".repeat(2000),
        issues: ["Fix it".repeat(1000)],
        fixes: 0,
        extra_rounds: 0,
        updated_at: AT,
        reviewers: [],
      }
      yield* setTask(t.id, { description, review: yield* toJson(review) })
      yield* (yield* Threads).appendFromAgent(t.id, [
        { type: "item.added", item: { id: "m1", type: "assistant_message", text: message, created_at: Timestamp.make(AT) } },
      ])
      yield* setTask((yield* task(ia, "Child")).id, { created_by: t.id, review: yield* toJson(review) })
      const seen = yield* m.ok("get_task", { task_id: "IA-1" })
      assert.isBelow(new TextEncoder().encode(yield* toJson(seen)).length, 10000)
      deep(pick(seen, "key", "title"), ["IA-1", "A large task"])
      const omitted = seen["omitted_fields"]
      for (const name of ["description", "last_message", "review", "created_tasks"]) {
        assert.isUndefined(seen[name], `${name} was inlined`)
        assert.isTrue(Array.isArray(omitted) && omitted.includes(name), name)
      }
      const length = (name: string) => at(seen, "field_lengths", name)
      deep([length("description"), length("last_message")], [chars(description), chars(message)])
      for (const [name, expected] of [
        ["description", description],
        ["last_message", message],
      ] as const) {
        let [offset, assembled] = [0, ""]
        for (;;) {
          const page = yield* m.ok("get_task_field", { task_id: t.id, field: name, offset })
          const content = str(page, "content")
          deep(pick(page, "format", "total_length"), ["text", length(name)])
          assert.isAtMost(chars(content), TASK_FIELD_DEFAULT_LIMIT)
          assembled += content
          if (typeof page["next_offset"] !== "number") break
          assert.isAbove(page["next_offset"], offset)
          offset = page["next_offset"]
        }
        eq(assembled, expected)
      }
      const rpage = yield* m.ok("get_task_field", { task_id: "IA-1", field: "review" })
      deep([...pick(rpage, "format", "total_length"), typeof rpage["next_offset"]], ["json", length("review"), "number"])
      const small = yield* task(ia, "Small task")
      yield* setTask(small.id, { description: 'aā🙂\n"\\\u0000z' })
      const page = (extra: Readonly<Record<string, unknown>>) => call(me, "get_task_field", { task_id: "IA-3", field: "description", ...extra })
      deep(pick(ok(yield* page({ offset: 1, limit: 3 })), "content", "length", "total_length", "next_offset"), ["ā🙂\n", 3, 8, 4])
      deep(pick(ok(yield* page({ offset: 7, limit: TASK_FIELD_MAX_LIMIT })), "content", "next_offset"), ["z", null])
      for (const offset of [8, 9, Number.MAX_SAFE_INTEGER]) deep(pick(ok(yield* page({ offset })), "content", "length", "next_offset"), ["", 0, null])
      for (const extra of [
        { offset: -1 },
        { offset: 1.5 },
        { offset: "1" },
        { offset: null },
        { limit: -1 },
        { limit: 0 },
        { limit: TASK_FIELD_MAX_LIMIT + 1 },
        { limit: 1.5 },
        { limit: "1" },
        { limit: null },
        { field: "session_id" },
      ])
        err(yield* page(extra))
      const seenSmall = yield* m.ok("get_task", { task_id: "IA-3" })
      eq(seenSmall["description"], 'aā🙂\n"\\\u0000z')
      for (const [name, content, format] of [
        ["last_message", "null", "json"],
        ["running", "false", "json"],
        ["title", "Small task", "text"],
      ] as const)
        deep([...pick(ok(yield* page({ field: name })), "content", "format"), at(seenSmall["field_lengths"], name)], [content, format, chars(content)])
      yield* setTask(small.id, { description: "" })
      deep(pick(ok(yield* page({})), "total_length", "content", "next_offset"), [0, "", null])
    }),
    "IA",
    "ia",
  )

  it.effect("the overview bounds escaped values and total inline size; reminder times parse cleanly", () =>
    Effect.gen(function* () {
      const details = Object.fromEntries(Array.from({ length: 30 }, (_, i) => [`field_${i}`, "x".repeat(900)]))
      const v = yield* overview(details)
      assert.isBelow((yield* toJson(v)).length, 10000)
      eq(typeof v["field_lengths"] === "object" && v["field_lengths"] !== null ? Object.keys(v["field_lengths"]).length : 0, 30)
      assert.isAtLeast(Array.isArray(v["omitted_fields"]) ? v["omitted_fields"].length : 0, 24)
      assert.isUndefined((yield* overview({ description: "\u0000".repeat(900) }))["description"])
      const now = DateTime.makeUnsafe("2026-10-26T10:00:00Z")
      const when = (s: string) => reminderTime(s, now, DateTime.zoneMakeOffset(0))
      for (const [input, expected] of [
        ["30m", "2026-10-26T10:30:00.000Z"],
        ["in 2 hours", "2026-10-26T12:00:00.000Z"],
        ["1d 12h", "2026-10-27T22:00:00.000Z"],
        ["1w", "2026-11-02T10:00:00.000Z"],
        ["2026-12-01T09:00:00Z", "2026-12-01T09:00:00Z"],
        [" ", ""],
        ["2026-12-01 09:30", "2026-12-01T09:30:00.000Z"],
        ["2026-12-01T09:00", "2026-12-01T09:00:00.000Z"],
        ["2026-12-01", "2026-12-01T09:00:00.000Z"],
      ] as const)
        eq(when(input), expected, input)
      eq(reminderTime("2026-12-01", now, DateTime.zoneMakeOffset(13 * 3600_000)), "2026-11-30T20:00:00.000Z")
      for (const s of ["soon", "2", "h", "3 fortnights", "99999d", "tomorrow", "2026-02-30", "2026-12-01 25:00"]) assert.isNull(when(s), s)
    }),
  )

  it.effect("profile access gates task fields, cross-board creation, and models", () =>
    Effect.gen(function* () {
      const [personal, work, lab] = [yield* profile("personal"), yield* profile("work"), yield* profile("lab")]
      const ids: Record<string, string> = {}
      for (const [p, name, key] of [
        [personal, "own", "IA"],
        [work, "work", "IA"],
        [lab, "lab", "LAB"],
      ] as const) {
        const t = yield* task(yield* project(p, name, key), name)
        yield* setTask(t.id, { description: name })
        ids[name] = t.id
      }
      const me = yield* agentOf(personal)
      const get = (extra: Readonly<Record<string, unknown>>) => call(me, "get_task_field", { task_id: "IA-1", field: "description", ...extra })
      for (const extra of [{ task_id: ids["work"] }, { profile: "work" }, { task_id: "work:IA-1" }]) err(yield* get(extra))
      const sd = yield* project(work, "site-deploy", "SD")
      const theirs = yield* task(sd, "Theirs")
      const m = bound(me)
      for (const r of [theirs.id, "SD-1", "work:SD-1"])
        assert.match(yield* m.err("update_task", { task_id: r, model: "opus" }), /^not found: task |doesn't let agents in profile personal/)
      assert.match(yield* m.err("create_task", { title: "Sneaky", project_id: "work:SD", model: "opus" }), /^project |doesn't let agents in profile personal/)
      assert.isNull((yield* (yield* Tasks).get(theirs.id)).model)
      const kiw = yield* project(personal, "kiwicd", "KIW")
      const orch = bound(yield* agentOn(yield* task(kiw, "orchestrate")))
      inc(yield* orch.err("create_task", { title: "x", project_id: "work:SD" }), "doesn't let agents in profile personal")
      yield* grant(work, ["personal"])
      for (const [extra, expected] of [
        [{}, "own"],
        [{ profile: "work" }, "work"],
        [{ task_id: "work:ia-1" }, "work"],
        [{ task_id: ids["work"] }, "work"],
      ] as const)
        eq(ok(yield* get(extra))["content"], expected)
      err(yield* get({ task_id: "LAB-1" }))
      yield* m.ok("update_task", { task_id: "work:SD-1", model: "opus" })
      eq((yield* (yield* Tasks).get(theirs.id)).model, "opus")
      const t = yield* orch.ok("create_task", { title: "Follow-up", project_id: "SD", start: false })
      deep([...pick(t, "key", "profile"), (yield* (yield* Tasks).get(idOf(t))).profile_id], ["SD-2", "work", work.id])
      eq((yield* orch.ok("create_task", { title: "Here", start: false }))["key"], "KIW-2")
      eq(yield* orch.err("create_task", { title: "?", profile: "work" }), "project_id is required (use list_projects)")
      eq((yield* orch.ok("update_task", { task_id: "work:SD-2", title: "Renamed" }))["title"], "Renamed")
    }).pipe(Effect.provide(TestMcp())),
  )

  tBoard(
    "stars, reminders, pr_url, and bad marks leave no task behind",
    Effect.fnUntraced(function* ({ proj: kiw, m }) {
      const cr = (a: Readonly<Record<string, unknown>>) => m.ok("create_task", { project_id: "KIW", start: false, ...a })
      const up = (a: Readonly<Record<string, unknown>>) => m.ok("update_task", { task_id: "KIW-1", ...a })
      const upErr = (a: Readonly<Record<string, unknown>>) => m.err("update_task", { task_id: "KIW-1", ...a })
      for (const [args, why] of [
        [{ reminder: "Check CI" }, "needs remind_at"],
        [{ starred: "yes" }, "schema"],
        [{ remind_at: "2h", reminder: "x".repeat(501) }, "at most 500"],
        [{ remind_at: 5 }, "schema"],
        [{ remind_at: "whenever" }, "remind_at must be"],
      ] as const) {
        inc(yield* m.err("create_task", { ...args, title: "Bad", project_id: "KIW" }), why)
        eq((yield* (yield* Tasks).list({ _tag: "ByProject", project_id: kiw.id })).length, 0, `${why} left a task`)
      }
      let t = yield* cr({ title: "Later", starred: true, remind_at: "2h", reminder: " Check CI " })
      deep(pick(t, "starred", "reminder", "remind_at"), [true, "Check CI", "1970-01-01T02:00:00.000Z"])
      t = yield* up({ remind_at: "2030-01-02T09:00:00+13:00", starred: false })
      deep(pick(t, "remind_at", "reminder", "starred"), ["2030-01-01T20:00:00.000Z", "Check CI", undefined])
      yield* upErr({ starred: "yes" })
      yield* upErr({ remind_at: 5 })
      eq(yield* upErr({ remind_at: "soon" }), BAD_REMIND_AT)
      t = yield* up({ remind_at: "" })
      const stored = yield* (yield* Tasks).get(idOf(t))
      deep([t["remind_at"], stored.remind_at, stored.reminder], [undefined, null, null])
      inc(yield* upErr({ reminder: "Why" }), "needs remind_at")
      yield* m.err("create_task", { title: "Bad", remind_at: "whenever", project_id: "KIW" })
      eq((yield* (yield* Tasks).list({ _tag: "ByProject", project_id: kiw.id })).length, 1)
      const url = "https://github.com/dire-kiwi/kiwicd/pull/7"
      eq((yield* up({ pr_url: ` ${url} ` }))["pr_url"], url)
      inc(yield* upErr({ pr_url: "#7" }), "pr_url must be")
      assert.isNull((yield* up({ pr_url: "" }))["pr_url"])
      eq((yield* cr({ title: "Good", remind_at: "1d", reminder: "Look again" }))["reminder"], "Look again")
      const sc = yield* m.ok("create_task", { type: "scratch", title: "Scratch", starred: true, remind_at: "2h", reminder: "Come back to this" })
      deep(pick(sc, "starred", "reminder", "key"), [true, "Come back to this", "S-1"])
    }),
  )

  tBoard(
    "scratch tasks, dependencies, todo holds, and model/effort",
    Effect.fnUntraced(function* ({ p, proj: web, m }) {
      const cr = (a: Readonly<Record<string, unknown>>) => m.ok("create_task", { project_id: "WEB", start: false, ...a })
      const up = (id: unknown, a: Readonly<Record<string, unknown>>) => m.ok("update_task", { task_id: id, ...a })
      let t = yield* m.ok("create_task", { title: "Try it", type: "scratch", start: false })
      deep(pick(t, "key", "type", "project_id"), ["S-1", "scratch", null])
      yield* m.err("create_task", { title: "x", project_id: "WEB", type: "subproject" })
      yield* m.err("create_task", { title: "x", project_id: "WEB", is_subproject: true })
      eq((yield* m.ok("get_task", { task_id: "s-1" }))["title"], "Try it")
      yield* m.err("get_task", { task_id: "S-2" })
      deep(keys(yield* m.list("list_tasks", { project_id: "all" }), "key"), ["personal:S-1"])
      t = yield* cr({ title: "Ask", type: "scratch" })
      deep(pick(t, "key", "type", "project_id"), ["WEB-1", "scratch", web.id])
      const worker = bound(yield* agentOn(yield* (yield* Tasks).get(idOf(t))))
      deep(pick(yield* worker.ok("create_task", { title: "Elsewhere", type: "scratch", start: false }), "key", "project_id"), ["S-2", null])
      yield* project(p, "other", "OT")
      yield* m.ok("create_task", { title: "Elsewhere", project_id: "OT", start: false })
      const after = yield* cr({ title: "After", depends_on: ["WEB-1"] })
      deep(after["depends_on"], [{ key: "WEB-1", title: "Ask", status: "todo", merged: false }])
      inc(yield* m.err("update_task", { task_id: "WEB-1", depends_on: ["WEB-2"] }), "already depends")
      inc(yield* m.err("update_task", { task_id: "WEB-2", depends_on: ["OT-1"] }), "same project")
      assert.isUndefined((yield* up("WEB-2", { depends_on: [] }))["depends_on"])
      const tasks = yield* Tasks
      const held = yield* task(web, "Held")
      yield* setTask(held.id, { status: "in_progress", todos: '[{"text":"Add tests","status":"pending"}]' })
      for (const status of ["in_review", "done", "backlog"]) {
        const e = yield* m.err("update_task", { task_id: held.key, status })
        assert.isTrue(e.includes("1 unfinished item") && e.includes("- [pending] Add tests") && e.includes("send_to_task"), e)
        eq((yield* tasks.get(held.id)).status, "in_progress")
      }
      yield* m.err("update_task", { task_id: held.key, status: "in_review", todos_override: true })
      eq((yield* up(held.key, { title: "Renamed" }))["title"], "Renamed")
      eq((yield* up(held.key, { status: "needs_attention" }))["status"], "needs_attention")
      yield* setTask(held.id, { status: "in_progress", todos: "[]" })
      eq((yield* up(held.key, { status: "in_review" }))["status"], "in_review")
      const row = (v: Readonly<Record<string, unknown>>) => Effect.map(tasks.get(idOf(v)), (x): ReadonlyArray<string | null> => [x.model, x.effort])
      deep(pick(yield* cr({ title: "On Fable", model: "fable", effort: "low" }), "model", "effort"), ["fable", "low"])
      deep(yield* row(yield* cr({ title: "M", model: "claude-opus-5-5" })), ["claude-opus-5-5", null])
      deep(yield* row(yield* m.ok("create_task", { title: "S", type: "scratch", model: "haiku", effort: "high", start: false })), ["haiku", "high"])
      const d = yield* cr({ title: "D" })
      deep([...(yield* row(d)), "model" in d, "effort" in d], [null, null, false, false])
      deep(pick(yield* up(d["key"], { model: "sonnet", effort: "medium" }), "model", "effort"), ["sonnet", "medium"])
      for (const [patch, expected] of [
        [{ effort: "xhigh" }, ["sonnet", "xhigh"]],
        [{ model: "" }, [null, "xhigh"]],
        [{ effort: "" }, [null, null]],
      ] as const) {
        yield* up(d["key"], patch)
        deep(yield* row(d), expected)
      }
      yield* m.err("create_task", { title: "T", project_id: "WEB", effort: "huge", start: false })
      yield* m.err("update_task", { task_id: d["key"], effort: "huge" })
      yield* m.err("update_task", { task_id: d["key"], model: 5 })
      eq((yield* tasks.list({ _tag: "ByProfile", profile_id: p.id })).filter((x) => x.title === "T").length, 0)
    }),
    "WEB",
    "web",
  )

  it.effect("a group task creates tasks in its group's projects, and lists only those the caller can reach", () =>
    Effect.gen(function* () {
      const [personal, work, lab] = [yield* profile("personal"), yield* profile("work", ["personal"]), yield* profile("lab")]
      yield* grant(personal, ["lab"])
      const [projects, tasks] = [yield* Projects, yield* Tasks]
      const [web, api] = [yield* project(personal, "web", "WEB"), yield* project(personal, "api", "API")]
      yield* project(work, "sd", "SD")
      for (const x of [web, api]) yield* projects.update(x.id, { group_name: "Shop" })
      const planner = yield* tasks.create({ profile_id: personal.id, group: "Shop", title: "Plan checkout" }, { _tag: "User" })
      const me = yield* agentOn(planner)
      const m = bound(me)
      inc(yield* m.err("create_task", { title: "x" }), "project_id is required")
      const t = yield* m.ok("create_task", { title: "Cart API", project_id: "API", start: false })
      deep([t["key"], (yield* tasks.get(idOf(t))).created_by], ["API-1", planner.id])
      yield* m.ok("create_task", { title: "Theirs", project_id: "work:SD", start: false })
      deep(pick(yield* m.ok("get_task", { task_id: planner.id }), "key", "group_task"), ["G-1", "Shop"])
      const created = (caller: typeof me) =>
        call(caller, "get_task_field", { task_id: planner.id, field: "created_tasks", limit: TASK_FIELD_MAX_LIMIT }).pipe(
          Effect.flatMap((r) => Schema.decodeEffect(Titles)(str(ok(r), "content"))),
          Effect.orDie,
          Effect.map((all) => all.map((x) => x.title).toSorted(byText)),
        )
      deep(yield* created(yield* agentOf(personal)), ["Cart API", "Theirs"])
      deep(yield* created(yield* agentOf(lab)), ["Cart API"])
      yield* grant(work, [])
      deep(yield* created(yield* agentOf(personal)), ["Cart API"])
      deep(pick(yield* m.ok("update_task", { task_id: "g-1", title: "Plan the checkout" }), "id", "key"), [planner.id, "G-1"])
      yield* m.err("get_task", { task_id: "G-9" })
      inc(yield* m.err("update_task", { task_id: planner.id, depends_on: ["API-1"] }), "only tasks in a project")
      yield* m.ok("update_task", { task_id: planner.id, depends_on: [] })
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("tasks merge into another task, and create_task makes sets across repositories (HE-117)", () =>
    Effect.gen(function* () {
      const p = yield* profile("personal")
      for (const key of ["WEB", "API"])
        yield* (yield* Projects).create({ profile_id: p.id, name: key.toLowerCase(), key, repo_path: yield* gitRepo }).pipe(Effect.orDie)
      const m = bound(yield* agentOf(p))
      const up = (id: unknown, a: Readonly<Record<string, unknown>>) => m.ok("update_task", { task_id: id, ...a })
      const target = yield* m.ok("create_task", { title: "Big", project_id: "WEB", use_worktree: true, start: false })
      const a = yield* m.ok("create_task", { title: "Part", project_id: "WEB", use_worktree: true, merges_into: "web-1", start: false })
      const bigRef = { key: "WEB-1", title: "Big", status: "todo", merged: false }
      deep(pick(a, "merges_into", "start_from"), [bigRef, "task WEB-1"])
      deep((yield* m.ok("get_task", { task_id: target["key"] }))["merging_into_it"], [{ key: "WEB-2", title: "Part", status: "todo", merged: false }])
      assert.isUndefined((yield* up("WEB-2", { merges_into: "" }))["merges_into"])
      deep((yield* up("WEB-2", { merges_into: "WEB-1" }))["merges_into"], bigRef)
      inc(yield* m.err("update_task", { task_id: "WEB-1", merges_into: "WEB-2" }), "merges into this task already")
      inc(String((yield* up("WEB-1", { status: "done", resolution: "wont_fix" }))["note"]), "Tasks merge into this one and aren't done: WEB-2")
      yield* up("WEB-1", { status: "todo" })
      const listed = yield* m.list("list_tasks", { project_id: "WEB" })
      deep(
        listed.map((t) => [t["key"], at(t, "merges_into", "key") ?? null, Array.isArray(t["merging_into_it"]) ? t["merging_into_it"].length : 0]),
        [
          ["WEB-1", null, 1],
          ["WEB-2", "WEB-1", 0],
        ],
      )
      const lead = yield* m.ok("create_task", { title: "Rename the field", project_id: "API", also_in: ["web"], start: false })
      const other = yield* m.ok("get_task", { task_id: "WEB-3" })
      const set = [
        { key: "API-1", title: "Rename the field", status: "todo", merged: false, project_id: lead["project_id"], lead: true },
        { key: "WEB-3", title: "Rename the field", status: "todo", merged: false, project_id: other["project_id"], lead: false },
      ]
      for (const t of [lead, other]) deep(pick(t, "branch", "set_branch", "pen", "set"), [null, "ia/api-1-rename-the-field", "Rename the field", set])
      for (const [args, why] of [
        [{ title: "Notes", type: "scratch", also_in: ["WEB"], project_id: "API" }, "a scratch task can't be"],
        [{ title: "Notes", type: "scratch", also_in: ["WEB"] }, "a scratch task can't be"],
        [{ title: "Part", project_id: "API", merges_into: "API-1", also_in: ["WEB"] }, "can't merge into"],
        [{ title: "Here", project_id: "API", use_worktree: false, also_in: ["WEB"] }, "leave use_worktree on"],
      ] as const)
        inc(yield* m.err("create_task", args), why)
      deep([(yield* m.list("list_tasks", { project_id: "WEB" })).length, (yield* m.list("list_tasks", { project_id: "all" })).length], [3, 4])
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("the board's server lists tools per audience with valid JSON schemas", () =>
    Effect.gen(function* () {
      const servers = yield* McpServers
      const namesOf = (audience: "thread" | "assistant" | "learning" | "review") =>
        Effect.map(servers.tools("huntaway", audience), (ts) => ts.map((t) => t.name).filter((n) => !n.startsWith("test_") && n !== "wait"))
      const board = yield* namesOf("thread")
      const boardList =
        "request_user_input finish_work background_wait list_projects list_tasks get_task get_task_field create_task update_task delete_task list_pens create_pen update_pen delete_pen send_to_task a2ui_rules a2ui_check get_project learning_set"
      deep(board, words(boardList))
      deep(
        yield* namesOf("assistant"),
        words(
          "request_user_input finish_work request_connection track_work untrack_work list_tracked_work background_wait list_projects list_tasks get_task get_task_field create_task update_task delete_task list_pens create_pen update_pen delete_pen send_to_task suggest_task_actions a2ui_rules a2ui_check get_project list_automations create_automation update_automation delete_automation run_automation list_workflows create_workflow update_workflow delete_workflow run_workflow learning_set",
        ),
      )
      const learning = yield* namesOf("learning")
      const subjectTools = words("learning_get learning_set quiz_ask quiz_prepare quiz_hint quiz_mark learning_finish guide_publish guide_answer")
      deep(learning.slice(-subjectTools.length), subjectTools)
      deep(
        learning.filter((n) => n === "learning_set" || !subjectTools.includes(n)),
        board,
      )
      for (const tool of [...(yield* servers.tools("huntaway", "assistant")), ...(yield* servers.tools("settings", "assistant"))]) {
        eq(at(tool.inputSchema, "type"), "object", tool.name)
        assert.isUndefined(at(tool.inputSchema, "not"), tool.name)
        assert.notMatch(yield* toJson(tool.inputSchema), /"enum":\[(?:[^\]]*,)?""[,\]]/u, tool.name)
      }
      deep(
        (yield* namesOf("review")).filter((n) => n !== "submit_test_review"),
        words("request_user_input background_wait list_projects list_tasks get_task get_task_field get_project submit_review"),
      )
      const create = (yield* servers.tools("huntaway", "thread")).find((t) => t.name === "create_task")
      deep(
        Object.keys(Object(at(create?.inputSchema, "properties"))).toSorted(byText),
        words(
          "also_in claude_config_id depends_on description effort labels merges_into model pen profile project_id remind_at reminder resolution starred start start_from status subproject title type use_worktree",
        ),
      )
      deep(create?.inputSchema["required"], ["title"])
    }).pipe(Effect.provide(TestMcp())),
  )

  tBoard(
    "agents arrange tasks in pens and read project settings/prompts",
    Effect.fnUntraced(function* ({ p, proj: web, m }) {
      yield* project(p, "api", "API")
      const wt = yield* m.ok("create_task", { title: "Web thing", project_id: "WEB", start: false })
      const api = yield* m.ok("create_task", { title: "API thing", project_id: "API", start: false })
      const scratch = yield* m.ok("create_task", { title: "Notes", type: "scratch", start: false })
      eq((yield* m.ok("update_task", { task_id: wt["key"], pen: "Today" }))["pen"], "Today")
      eq((yield* m.ok("update_task", { task_id: api["key"], pen: "today" }))["pen"], "Today")
      eq((yield* m.ok("update_task", { task_id: scratch["key"], pen: "Parked" }))["pen"], "Parked")
      const pens = yield* m.list("list_pens", {})
      deep(
        pens.map((x) => [x["name"], x["index"], Array.isArray(x["tasks"]) ? x["tasks"].map((y: unknown) => at(y, "key")).toSorted(byText) : []]),
        [
          ["Today", 0, ["API-1", "WEB-1"]],
          ["Parked", 1, ["S-1"]],
        ],
      )
      deep((yield* m.list("list_tasks", { pen: "Today" })).map((x) => x["key"]).toSorted(byText), ["API-1", "WEB-1"])
      deep(yield* m.list("list_tasks", { pen: "none" }), [])
      eq(yield* m.err("list_tasks", { pen: "Nope" }), "not found: pen Nope")
      assert.isUndefined((yield* m.ok("update_task", { task_id: api["key"], pen: "" }))["pen"])
      eq((yield* m.ok("create_task", { title: "Another", project_id: "WEB", pen: "Fresh", start: false }))["pen"], "Fresh")
      deep(list(yield* call(yield* agentOf(yield* profile("work")), "list_pens", {})), [])
      const caller = bound(yield* agentOn(yield* task(web, "Caller")))
      deep(pick(yield* caller.ok("get_project", {}), "key", "merge_prompt.default"), ["WEB", true])
      yield* (yield* Projects).update(web.id, { merge_prompt: "Squash-merge it." })
      deep((yield* caller.ok("get_project", { project_id: "WEB" }))["merge_prompt"], { instructions: "Squash-merge it.", default: false })
      eq(yield* m.err("get_project", {}), "project_id is required (use list_projects)")
      assert.isAbove((yield* (yield* SqlClient.SqlClient)<{ readonly n: number }>`SELECT COUNT(*) AS n FROM mcp_calls`.pipe(Effect.orDie))[0]?.n ?? 0, 0)
    }),
    "WEB",
    "web",
  )
})
