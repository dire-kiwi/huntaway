import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import type { ProjectPatch, Workflow, WorkflowNode } from "@huntaway/contracts"
import { toJson } from "../platform/columns.ts"
import { Projects } from "../projects/Projects.ts"
import * as B from "./tests/board.ts"
import { Workflows } from "./Workflows.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const change = (patch: ProjectPatch) =>
  Effect.andThen(
    Effect.flatMap(Projects, (p) => p.update(B.PROJECT, patch)),
    B.settle,
  )
const own = Effect.flatMap(Workflows, (w) => w.list(B.PROJECT))
const nodes = (w: Workflow): Readonly<Record<string, WorkflowNode>> => Object.fromEntries(w.graph.nodes.map((n) => [n.id, n]))
const agentOf = (n: WorkflowNode | undefined) => (n?.kind === "agent" ? n : assert.fail(`not an agent step: ${n?.id ?? "none"}`))

describe("the Review tab's reviews as a workflow", () => {
  it.effect("turning use_workflows on moves reviews into a workflow and clamps settings to what an agent step supports", () =>
    B.onBoard(
      Effect.gen(function* () {
        yield* B.workable()
        const sql = yield* SqlClient.SqlClient
        yield* sql`INSERT INTO agent_configs ${sql.insert({ id: "cfg", name: "Other", config_dir: "/other", agent: "claude", created_at: B.AT })}`
        const summarizers = yield* toJson([{ claude_config_id: null, model: "haiku", effort: null, name: "Short", skills: ["brief"] }])
        yield* sql`UPDATE profiles SET claude_config_ids = '["cfg"]', summarizers = ${summarizers} WHERE id = 'p'`
        const reviewers = yield* toJson([
          { claude_config_id: "cfg", model: null, effort: "high", prompt: "Look for races." },
          { claude_config_id: "gone", model: "opus", effort: null },
        ])
        yield* B.setProject({ use_workflows: 0, auto_review: 1, auto_summary: 1, review_rounds: 3, reviewers })
        yield* change({ use_workflows: true })
        const all = yield* own
        assert.strictEqual(all.length, 1)
        const w = all[0] ?? assert.fail("no workflow")
        eq([w.name, w.enabled], ["Review and summarise", true])
        const n = nodes(w)
        const [r1, r2, s] = [agentOf(n["reviewer1"]), agentOf(n["reviewer2"]), agentOf(n["summary"])]
        eq(
          [n["start"]?.kind, n["start"]?.kind === "column" ? n["start"].status : null, n["changed"]?.kind === "condition" ? n["changed"].check : null],
          ["column", "in_review", "changed"],
        )
        eq(
          [r1.claude_config_id, r1.effort, r1.prompt, r1.output, r2.claude_config_id, r2.model],
          ["cfg", "high", "Look for races.", "verdict", undefined, "opus"],
        )
        eq(
          [n["fix"]?.kind === "send_to_task" ? n["fix"].max_rounds : null, s.name, s.model, s.skills, s.join, s.output],
          [3, "Short", "haiku", ["brief"], "all", "text"],
        )
        const has = (from: string, port: string, to: string) => w.graph.edges.some((e) => e.from === from && e.port === port && e.to === to)
        assert.isTrue(
          has("start", "done", "changed") &&
            has("changed", "yes", "reviewer1") &&
            has("changed", "yes", "reviewer2") &&
            has("reviewer1", "issues", "fix") &&
            has("reviewer2", "pass", "summary"),
        )

        yield* change({ use_workflows: false })
        yield* change({ use_workflows: true })
        assert.strictEqual((yield* own).length, 1)
        yield* change({ use_workflows: false, auto_review: false })
        yield* (yield* Workflows).delete(w.id)
        yield* change({ use_workflows: true })
        assert.strictEqual((yield* own).length, 0)
        yield* change({ use_workflows: false, auto_review: true, auto_summary: false, reviewers: [] })
        yield* change({ use_workflows: true })
        const [r] = yield* own
        eq([r?.name, r?.graph.nodes.map((x) => x.id).toSorted()], ["Review", ["changed", "fix", "reviewer", "start"]])
        yield* (yield* Workflows).delete(r?.id ?? assert.fail("no review workflow"))

        const skills = Array.from({ length: 12 }, (_, i) => `/skill${i + 1}`)
        const clamped = yield* toJson([{ claude_config_id: null, model: "--dangerous flag", effort: "turbo", skills, prompt: "é".repeat(15_000) }])
        yield* B.setProject({ use_workflows: 0, auto_review: 1, auto_summary: 0, reviewers: clamped })
        yield* change({ use_workflows: true })
        const w2 = (yield* own)[0] ?? assert.fail("the reviews weren't moved")
        const rc = agentOf(nodes(w2)["reviewer"])
        eq([rc.skills, rc.effort, rc.model], [skills.slice(0, 10).map((x) => x.slice(1)), undefined, undefined])
        assert.isTrue(new TextEncoder().encode(rc.prompt).length <= 20_000 && rc.prompt.length === 10_000 && !rc.prompt.includes("\uFFFD"))
      }),
    ),
  )
})
