import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { WorkflowId, WorkflowRunId } from "@huntaway/contracts"
import type { WorkflowGraph, WorkflowNodeRun } from "@huntaway/contracts"
import { render } from "./graph.ts"
import * as B from "./tests/board.ts"

const bareRun = (graph: WorkflowGraph, nodes: Readonly<Record<string, WorkflowNodeRun>>, head: string | null = null) => ({
  id: WorkflowRunId.make("r"),
  workflow_id: WorkflowId.make("w"),
  graph,
  nodes,
  head,
})

const wired = (next: boolean) =>
  B.g(
    [
      B.col("work", "in_progress"),
      B.col("review", "in_review"),
      B.agt("reviewer", "Reviewer", { output: "verdict" }),
      { id: "task", kind: "task" },
      { id: "rules", kind: "text", text: "Rules for {{task.key}}." },
      { id: "base", kind: "project_prompt", which: "start" },
      { id: "plan", kind: "switch", check: "label", value: "plan" },
      { id: "planned", kind: "text", text: "Follow the plan." },
      { id: "join", kind: "join", separator: "\\n", count: 3 },
      { id: "compose", kind: "compose", template: "# {{title}}\n\n{{body}}\n\nFix: {{issues}}{{note}}" },
    ],
    [
      "work:done->review, review:done->reviewer, task:title->compose.title, base:text->join.in1, rules:text->join.in2",
      "plan:text->join.in3, planned:text->plan.yes, join:text->compose.body, reviewer:issues->compose.issues, compose:text->work.prompt",
      ...(next ? ["work:next->compose.note"] : []),
    ].join(", "),
  )

const TASK_FIELDS = { title: "Fix the thing", description: "Make it work.", branch: "ia/x-1", pr_url: null, labels: [], task_type: null }

describe("values", () => {
  it("templates take the task, earlier steps, and A/B test paths", () => {
    const run = bareRun(B.readGraphSync(B.REVIEW), { review: { state: "done", port: "issues", text: "Nearly.", issues: ["a bug", "another"] } }, "abc")
    assert.strictEqual(
      render("{{task.key}} {{ task.title }} on {{branch}} at {{commit}}: {{review.text}}\n{{issues}} {{nope}} {{unclosed", {
        task: TASK_FIELDS,
        key: "X-1",
        workflow: "W",
        run,
      }),
      "X-1 Fix the thing on ia/x-1 at abc: Nearly.\n1. a bug\n\n2. another {{nope}} {{unclosed",
    )
    const ab = B.readGraphSync(B.g([B.trig("t", "manual"), { id: "ab", kind: "split", weights: [1, 1] }]))
    const abRun = bareRun(ab, { ab: { state: "done", port: "b", text: "B" }, t: { state: "done", port: "out" } })
    assert.strictEqual(
      render("path {{ab.path}}, {{t.path}}", { task: { ...TASK_FIELDS, title: "T", description: "", branch: null }, key: "X-1", workflow: "W", run: abRun }),
      "path B, {{t.path}}",
    )
  })

  it.effect("wired prompts take the task, last review, next note, and feed send_to_task without adding data nodes to run", () =>
    B.onBoard(
      Effect.gen(function* () {
        yield* B.workable()
        yield* B.setTask(B.TASK, { labels: ["plan"], session_id: "sess" })
        const w = yield* B.make(wired(false))
        yield* B.runByHand(
          w,
          { review: { state: "done", port: "done", start: true }, reviewer: { state: "done", port: "issues", issues: ["It crashes."] } },
          { state: "done" },
        )
        const facts = (yield* B.engine).facts
        const start = Effect.flatMap(B.task(), (t) => facts.startInstructions(t, { start_prompt: null }))
        const note = "When you're done, end your turn with a summary of what you did. The board then moves the task to In review."
        assert.strictEqual(
          yield* start,
          `# Fix the thing\n\nStart working on this task.\nRules for X-1.\nFollow the plan.\n\nFix: 1. It crashes.{{note}}\n\n${note}`,
        )
        yield* B.updateGraph(w.id, wired(true))
        assert.strictEqual(yield* start, `# Fix the thing\n\nStart working on this task.\nRules for X-1.\nFollow the plan.\n\nFix: 1. It crashes.${note}`)
        yield* B.setTask(B.TASK, { labels: [] })
        assert.notInclude((yield* start) ?? "", "Follow the plan.")

        const w2 = yield* B.make(
          B.g(
            [
              B.trig("start", "manual"),
              { id: "send", kind: "send_to_task", message: "unused", max_rounds: 2 },
              { id: "msg", kind: "compose", template: "Hello {{who}}, about {{task.key}}." },
              { id: "who", kind: "task" },
            ],
            "start:out->send, who:title->msg.who, msg:text->send.message",
          ),
          "Send",
        )
        const run = yield* (yield* B.engine).run(w2.id, B.TASK)
        assert.deepStrictEqual(
          [run.state, Object.keys(run.nodes).toSorted(), yield* B.lastSent(), (yield* B.latest(w2)).nodes["send"]?.port],
          ["done", ["send", "start"], "Hello Fix the thing, about X-1.", "sent"],
        )
      }),
    ),
  )
})
