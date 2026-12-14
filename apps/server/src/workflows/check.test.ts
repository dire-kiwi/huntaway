import { assert, describe, it } from "@effect/vitest"
import { Result } from "effect"
import type { WorkflowGraph } from "@huntaway/contracts"
import { checkGraph } from "./check.ts"
import { readGraph } from "./read.ts"
import { agt, col, cond, g, REVIEW, setSt, trig } from "./tests/board.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const checked = (x: unknown, configs: ReadonlyArray<string> = []): Result.Result<WorkflowGraph, string> => {
  const read = readGraph(x)
  return Result.isFailure(read) ? Result.fail(`graph: ${read.failure}`) : checkGraph(read.success, configs)
}
const ok = (x: unknown, configs: ReadonlyArray<string> = []): WorkflowGraph => {
  const r = checked(x, configs)
  if (Result.isFailure(r)) throw new Error(r.failure)
  return r.success
}
const bad = (x: unknown, what: string) => {
  const r = checked(x)
  assert.isTrue(Result.isFailure(r), `refused: ${what}`)
  if (Result.isFailure(r)) assert.include(r.failure, what)
}

export const reviewGraph = REVIEW
const manual = trig("a", "manual")
const abGraph = (split: Record<string, unknown>, paths: number) =>
  g(
    [trig("t", "manual"), { id: "ab", kind: "split", ...split }, ...Array.from({ length: paths }, (_, i) => agt(`s${i}`, `S${i}`))],
    ["t:out->ab", ...Array.from({ length: paths }, (_, i) => `ab:${"abcdefgh"[i] ?? ""}->s${i}`)].join(", "),
  )
const agentGraph = (o: Record<string, unknown>) => g([trig("t", "manual"), agt("a", "A", { output: "text", ...o })], "t:out->a")
const inProgress = (n: Record<string, unknown>) => g([col("work", "in_progress", n), cond("c", "has_pr")], "work:done->c")

describe("checking a graph", () => {
  it("a graph needs a start, real ports and no loops", () => {
    ok(reviewGraph)
    ok(g([col("w", "in_progress"), agt("r", "R", { output: "verdict" }), col("v", "in_review")], "w:done->v, v:done->r, r:issues->w"))
    const invalid: ReadonlyArray<readonly [unknown, string]> = [
      [g([]), "needs a column node"],
      [g([trig("a", "status")]), "needs its column"],
      [g([manual, trig("b", "manual")]), "one start"],
      [g([manual, setSt("b", "todo")], "a:yes->b"), "has no port yes"],
      [g([manual, setSt("b", "todo")], "b:out->a"), "into the start"],
      [g([manual, agt("b", "B"), agt("c", "C")], "a:out->b, b:done->c, c:done->b"), "loop through b"],
      [g([manual, col("b", "nowhere")]), "unknown column"],
      [g([manual, col("b", "done", { prompt: "Hi" })]), "no work in Done"],
      [g([manual, col("b", "needs_attention", { prompt: "Hi" })]), "waits for the user"],
      [g([manual, col("b", "done")], "a:out->b"), "into Done"],
      [g([col("b", "in_review"), setSt("c", "in_review")]), "two nodes are the column In review"],
      [g([col("b", "ready_for_merge", { done_when: "finish" })]), "when the task is merged"],
      [g([manual, agt("b", " ")]), "needs a name"],
      [g([manual, agt("b", "R", { claude_config_id: "nope" })]), "agent configs"],
      [g([manual, setSt("a", "todo")]), "two nodes"],
      [g([manual, { id: "b", kind: "teleport" }]), "graph: "],
      [g([manual, { id: "b", kind: "set_status" }]), "graph: "],
      [g([manual, { id: "c", kind: "text", text: "", label: "x".repeat(61) }]), "name is longer than 60"],
    ]
    for (const [x, msg] of invalid) bad(x, msg)

    const out = ok(
      g([
        trig("a", "manual", { status: "todo" }),
        agt("b", " R ", { model: " ", skills: ["/tldr", ""], disabled_mcp_servers: [" docs ", "docs", ""], label: "Not a value" }),
        { id: "c", kind: "text", text: "Hi", label: " Rules " },
        agt("d", "S", { disabled_mcp_servers: [" "] }),
      ]),
    )
    eq(out.nodes[0], { id: "a", kind: "trigger", on: "manual", x: 0, y: 0 })
    const b = out.nodes[1]
    eq(b?.kind === "agent" ? [b.name, b.model, b.skills, b.disabled_mcp_servers] : null, ["R", undefined, ["tldr"], ["docs"]])
    eq(
      [
        b !== undefined && "model" in b,
        b !== undefined && "label" in b,
        out.nodes[2]?.label,
        out.nodes[3] !== undefined && "disabled_mcp_servers" in out.nodes[3],
      ],
      [false, false, "Rules", false],
    )
  })

  it("an agent step's effort and model are checked", () => {
    for (const wrong of [{ effort: "extreme" }, { model: "--dangerously-skip-permissions" }, { model: "opus plus" }, { model: "x".repeat(101) }])
      assert.isTrue(Result.isFailure(checked(agentGraph(wrong))), Object.values(wrong).join())
    const a = ok(agentGraph({ effort: " high ", model: " claude-opus-5-5[1m] " })).nodes.find((n) => n.id === "a")
    eq(a?.kind === "agent" ? [a.effort, a.model] : null, ["high", "claude-opus-5-5[1m]"])
    const blank = ok(agentGraph({ effort: " ", model: "" })).nodes.find((n) => n.id === "a")
    assert.isFalse(blank !== undefined && ("effort" in blank || "model" in blank))
    assert.isTrue(Result.isSuccess(checked(agentGraph({ claude_config_id: "c1" }), ["c1"])))
  })

  it("the new nodes and legacy triggers/moves are checked", () => {
    const out = ok(
      g(
        [
          trig("t", "finished", { status: "in_review" }),
          { id: "pr", kind: "open_pr", title: " {{task.key}} ", draft: true },
          agt("a", "A", { input_only: true }),
        ],
        "t:out->pr, pr:opened->a, pr:exists->a",
      ),
    )
    eq(out.nodes[0], { id: "t", kind: "column", status: "in_progress", prompt: "", x: 0, y: 0 })
    eq(out.edges[0], { from: "t", port: "done", to: "pr" })
    eq(out.nodes[1], { id: "pr", kind: "open_pr", title: "{{task.key}}", body: "", draft: true, x: 0, y: 0 })
    assert.strictEqual(out.nodes[2]?.kind === "agent" ? out.nodes[2].input_only : null, true)
    const plain = ok(g([manual, agt("b", "A")]))
    assert.isFalse(plain.nodes[1] !== undefined && "input_only" in plain.nodes[1])
    assert.isTrue(Result.isFailure(checked(g([manual, { id: "pr", kind: "open_pr" }], "pr:out->a"))))

    const legacy = readGraph(g([trig("t", "status", { status: "in_review" }), setSt("m", "needs_attention"), trig("h", "manual")], "t:out->m, h:out->m"))
    assert.isTrue(Result.isSuccess(legacy))
    if (Result.isFailure(legacy)) return
    eq(
      legacy.success.nodes.map((n) => [n.kind, n.kind === "column" ? n.status : n.kind === "trigger" ? n.on : ""]),
      [
        ["column", "in_review"],
        ["column", "needs_attention"],
        ["trigger", "manual"],
      ],
    )
    eq(
      legacy.success.edges.map((e) => e.port),
      ["done", "out"],
    )
  })

  it("data wires go from a value to an input, one each, and never round", () => {
    const nodes = [
      col("work", "in_progress"),
      { id: "t", kind: "text", text: "Use TDD." },
      { id: "u", kind: "text", text: "Be brief." },
      { id: "c", kind: "compose", template: "{{a}} {{b}}" },
      { id: "d", kind: "compose", template: "{{x}}" },
    ]
    ok(g(nodes, "t:text->c.a, u:text->c.b, c:text->work.prompt"))
    for (const [edges, msg] of [
      ["t:nope->c.a", "gives no value nope"],
      ["t:text->c.zz", "has no input zz"],
      ["t:text->c.a, u:text->c.a", "two wires"],
      ["work:done->t", "gives values, so no run goes into it"],
      ["t:done->work", "has no port done"],
      ["c:text->d.x, d:text->c.a", "values go round in a loop"],
    ] as const)
      bad(g(nodes, edges), msg)
    ok(g([col("work", "in_progress"), agt("r", "R", { output: "verdict" })], "work:done->r, r:issues->work.prompt"))
  })

  it("an In progress node's max_rounds and an A/B test's paths and weights are checked", () => {
    const five = ok(inProgress({ max_rounds: 5 })).nodes[0]
    assert.strictEqual(five?.kind === "column" ? five.max_rounds : null, 5)
    bad(inProgress({ max_rounds: 0 }), "1 to 20 times")
    bad(inProgress({ max_rounds: 21 }), "1 to 20 times")
    const review = ok(g([col("r", "in_review", { max_rounds: 5 })])).nodes[0]
    assert.isFalse(review !== undefined && "max_rounds" in review)

    eq(ok(g([manual, { id: "ab", kind: "split" }])).nodes[1], { id: "ab", kind: "split", weights: [50, 50], x: 0, y: 0 })
    ok(abGraph({ weights: [1, 0, 3], each_run: true }, 3))
    for (const [split, what, paths] of [
      [{ weights: [1] }, "2 to 8 paths", 1],
      [{ weights: [1, 1, 1, 1, 1, 1, 1, 1, 1] }, "2 to 8 paths", 8],
      [{ weights: [1, -1] }, "weights must be 0 to 1000", 2],
      [{ weights: [1, 1001] }, "weights must be 0 to 1000", 2],
      [{ weights: [0, 0] }, "a weight above 0", 2],
      [{ weights: [1, "2"] }, "graph: ", 2],
      [{ weights: [1, 1] }, "has no port c", 3],
    ] as const)
      bad(abGraph(split, paths), what)
  })
})
