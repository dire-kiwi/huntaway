import { assert, describe, it } from "@effect/vitest"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { Task } from "@huntaway/contracts"
import { storedEvents } from "./PushRepo.ts"
import { DEFAULT_EVENTS, endpointProblem, mergedEvents, notificationText, promptText, reportText, STOPPED, taskEvent, wants, wantsPrompt } from "./rules.ts"

type Seen = Pick<Task, "kind" | "status" | "running" | "review" | "attention_reason" | "key" | "title" | "resolution">
const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const task = (status: Task["status"], f: Partial<Seen> = {}): Seen => ({
  kind: "task",
  key: "WEB-3",
  title: "Fix the login",
  status,
  running: false,
  review: null,
  attention_reason: null,
  resolution: null,
  ...f,
})
const review = (state: "running" | "issues" | "passed"): Task["review"] => ({
  thread_id: TaskId.make("review"),
  state,
  head: null,
  summary: null,
  issues: [],
  fixes: 0,
  extra_rounds: 0,
  updated_at: Timestamp.make("2026-11-12T00:00:00.000Z"),
  reviewers: [],
})
const withf = (t: Seen, fields: Partial<Seen>): Seen => Object.assign({}, t, fields)
const d = (outcome: string, text: string, automation = "Inbox") => ({ automation, outcome, text })
const p = (tool_name: string, kind = "tool", input: unknown = {}) => promptText({ kind, tool_name, input })
const ev = (patch: Record<string, unknown>) => Object.assign({}, DEFAULT_EVENTS, patch)

describe("push rules", () => {
  it("notifies of task changes as the board's notifications do", () => {
    const working = task("in_progress", { running: true })
    const asks = task("needs_attention", { running: true, attention_reason: "Approve Bash?" })
    const reviewing = task("in_review", { review: review("running") })
    const passed = task("in_review", { review: review("passed") })
    const cases: ReadonlyArray<readonly [Seen, Seen, string | null]> = [
      [working, asks, "attention"],
      [asks, withf(asks, { attention_reason: "Approve Write?" }), null],
      [working, task("needs_attention", { attention_reason: STOPPED }), null],
      [working, withf(asks, { kind: "review" }), null],
      [working, reviewing, null],
      [reviewing, task("in_review", { review: review("issues") }), null],
      [reviewing, passed, "review"],
      [working, task("in_review"), "review"],
      [working, task("in_review", { running: true }), null],
      [passed, task("ready_for_merge"), "merge"],
      [task("ready_for_merge"), task("done"), "done"],
      [task("done"), task("done"), null],
    ]
    for (const [prev, cur, want] of cases) assert.strictEqual(taskEvent(prev, cur), want)
    eq(notificationText("attention", asks), { title: "WEB-3 Fix the login", body: "Needs attention: Approve Bash?" })
    assert.strictEqual(notificationText("review", passed).body, "Ready to review: its review passed")
    assert.strictEqual(notificationText("done", task("done", { resolution: "wont_fix" })).body, "Closed: won't fix")
    assert.strictEqual(notificationText("done", task("done", { resolution: "done" })).body, "Done")
    const long = notificationText("attention", withf(asks, { attention_reason: "x".repeat(300) })).body
    eq([Array.from(long).length, long.endsWith("…")], [200, true])
  })

  it("formats reports, prompts, endpoints, event merging, and device selection", () => {
    eq(reportText(d("reported", "\n\n- Two mails from the bank\nmore")), { title: "Inbox", body: "Two mails from the bank" })
    eq(
      [
        reportText(d("reported", "## Today\n\n**Dentist at 9:30**; two mails need you."))?.body,
        reportText(d("reported", ""))?.body,
        reportText(d("failed", "Out of usage"))?.body,
        Array.from(reportText(d("reported", "x".repeat(300)))?.body ?? "").length,
        reportText(d("asked", "x")),
        reportText(d("reported", "x", ""))?.title,
      ],
      ["Today", "Posted a report", "Failed: Out of usage", 200, null, "A routine"],
    )
    for (const [got, want] of [
      [p("Bash", "tool", { command: "rm -rf /tmp/secret-stuff" }), "Approve Bash?"],
      [p("AskUserQuestion"), "The agent has questions for you"],
      [p("ExitPlanMode"), "Plan ready for approval"],
      [p("mcp__huntaway__update_project", "project"), "Approve a project change?"],
      [p("mcp__huntaway__delete_task", "delete_task"), "Delete a task?"],
      [p("x", "automation", { automation: {} }), "Approve an automation?"],
      [p("x", "automation", { workflow: { id: "w" } }), "Approve a workflow?"],
    ] as const)
      assert.strictEqual(got, want)
    eq(
      ["https://push.example.com/send/abc", "http://127.0.0.1:9/push", "http://localhost/push", "http://push.example.com/x", "not a url"].map(endpointProblem),
      [null, null, null, "endpoint must be an https: URL", "endpoint must be a URL"],
    )

    const merged = mergedEvents(DEFAULT_EVENTS, { merge: true })
    eq(merged, ev({ merge: true }))
    const on = mergedEvents(merged, { replies: true, reports: false })
    eq([on.replies, on.reports, on.merge], [true, false, true])
    eq(storedEvents('{"attention":true,"review":true,"merge":false,"done":false}'), ev({ reports: false }))
    eq([storedEvents('{"replies":"yes"}'), storedEvents("not json")], [DEFAULT_EVENTS, DEFAULT_EVENTS])

    const [none, allPrompts] = [ev({ attention: false, review: false, reports: false }), ev({ prompts: "all" })]
    eq(
      [wants(none, "attention"), wants(Object.assign({}, none, { replies: true }), "reply"), wants(DEFAULT_EVENTS, "report"), wants(allPrompts, "prompt")],
      [false, true, true, false],
    )
    const [mine, routine, project] = [
      { kind: "task", task_type: "assistant" },
      { kind: "task", task_type: "routine" },
      { kind: "task", task_type: null },
    ] as const
    eq(
      [mine, routine, project].map((t) => wantsPrompt(DEFAULT_EVENTS, t)),
      [true, true, false],
    )
    eq(
      [wantsPrompt(allPrompts, project), wantsPrompt(allPrompts, { kind: "review", task_type: null }), wantsPrompt(ev({ prompts: "off" }), mine)],
      [true, false, false],
    )
  })
})
