import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, Layer, Ref, Schema } from "effect"
import { SqlClient } from "effect/sql"
import { CallId, ProfileId, RunId, Timestamp } from "@huntaway/contracts"
import { BLOCKED } from "@huntaway/shared"
import { fakeAgent, TestMcp, TestMcpOver, TestTools } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { ApprovalRules } from "../agents/ApprovalRules.ts"
import { Identity } from "../platform/Identity.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { McpHooks } from "./McpHooks.ts"
import { ToolError } from "./tool.ts"
import type { ToolResult } from "./tool.ts"
import { PRUNE_BATCH, RUN_ENDED, ToolCalls } from "./ToolCalls.ts"
import { deep, eq, err, inc } from "./tools/tests/board.ts"

const call = (agent: FakeAgent, id: string, tool: string, args: unknown) =>
  Effect.flatMap(ToolCalls, (calls) => calls.call({ call_id: CallId.make(id), run: agent.run.id, server: "huntaway", tool, args }))
const ok = (result: ToolResult) => (result._tag === "Ok" ? result.value : assert.fail(`it failed: ${result.message}`))
const Echoed = Schema.Struct({ text: Schema.String, task: Schema.String, profile: Schema.String, mode: Schema.String })
const echoed = (result: ToolResult) => {
  const value = ok(result)
  return Schema.is(Echoed)(value) ? value : assert.fail("not what test_echo says")
}
const touched = Effect.flatMap(TestTools, (tools) => tools.touched)
const exec = (statement: string, ...params: ReadonlyArray<string | number | null>) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => sql.unsafe(statement, params)).pipe(Effect.orDie)
const callRow = (id: string) =>
  Effect.flatMap(
    SqlClient.SqlClient,
    (sql) =>
      sql<{
        readonly status: string
        readonly result: string | null
        readonly error: string | null
        readonly task_id: string
      }>`SELECT status, result, error, task_id FROM mcp_calls WHERE id = ${id}`,
  ).pipe(
    Effect.orDie,
    Effect.map((rows) => rows[0]),
  )

const recordingHooks = (seen: Ref.Ref<ReadonlyArray<string>>, deny = false) =>
  Layer.succeed(
    McpHooks,
    McpHooks.of({
      callMade: (caller) => Ref.update(seen, (all) => [...all, `made:${caller.call_id}`]),
      askRule: (caller, name) =>
        Ref.update(seen, (all) => [...all, `ask:${caller.call_id}:${name}`]).pipe(
          Effect.andThen(deny ? Effect.fail(ToolError.other("The user denied this action.")) : Effect.void),
        ),
      cancelled: (_run, id) => Ref.update(seen, (all) => [...all, `cancelled:${id}`]),
    }),
  )
const withHooks = <A, E, R>(body: (seen: Ref.Ref<ReadonlyArray<string>>) => Effect.Effect<A, E, R>, deny = false) =>
  Effect.flatMap(Ref.make<ReadonlyArray<string>>([]), (seen) => body(seen).pipe(Effect.provide(TestMcp(recordingHooks(seen, deny)))))

describe("ToolCalls", () => {
  it.effect("runs once per id across retries, races, and dropped clients", () =>
    Effect.gen(function* () {
      const [tools, calls, agent] = [yield* TestTools, yield* ToolCalls, yield* fakeAgent()]
      deep(ok(yield* call(agent, "c1", "test_touch", { label: "once" })), { count: 1 })
      const row = yield* callRow("c1")
      deep([row?.status, row?.result, row?.error, row?.task_id], ["done", '{"count":1}', null, agent.run.task_id])
      deep([ok(yield* call(agent, "c1", "test_touch", { label: "once" })), yield* touched], [{ count: 1 }, ["once"]])
      inc(err(yield* call(agent, "c2", "test_touch", {})), "test_touch needs label")
      inc(err(yield* call(agent, "c2", "test_touch", { label: "now right" })), "test_touch needs label")
      deep(yield* touched, ["once"])

      const first = yield* Effect.forkChild(call(agent, "r1", "test_block", { key: "k" }))
      yield* tools.blocked("k")
      const second = yield* Effect.forkChild(call(agent, "r1", "test_block", { key: "k" }))
      deep([yield* calls.isRunning(CallId.make("r1")), (yield* callRow("r1"))?.status], [true, "executing"])
      yield* tools.release("k")
      deep([ok(yield* Fiber.join(first)), ok(yield* Fiber.join(second)), yield* calls.isRunning(CallId.make("r1"))], [{ key: "k" }, { key: "k" }, false])

      const gone = yield* Effect.forkChild(call(agent, "r2", "test_block", { key: "k2" }))
      yield* tools.blocked("k2")
      yield* Fiber.interrupt(gone)
      const again = yield* Effect.forkChild(call(agent, "r2", "test_block", { key: "k2" }))
      yield* tools.release("k2")
      deep([ok(yield* Fiber.join(again)), yield* touched], [{ key: "k2" }, ["once", "block:k", "block:k2"]])
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("restarts interrupt mutating calls, resume waits and pending-prompt calls, and skip unrecordable calls", () =>
    Effect.gen(function* () {
      const [tools, agent] = [yield* TestTools, yield* fakeAgent()]
      yield* Effect.gen(function* () {
        yield* Effect.forkChild(call(agent, "c1", "test_block", { key: "k" }))
        yield* Effect.forkChild(call(agent, "w1", "wait", { key: "w" }))
        yield* Effect.forkChild(call(agent, "p1", "test_block", { key: "p" }))
        yield* tools.blocked("k")
        yield* tools.blocked("w")
        yield* tools.blocked("p")
      }).pipe(Effect.provide(TestMcpOver()))
      deep([(yield* callRow("c1"))?.status, (yield* callRow("w1"))?.status], ["executing", "executing"])
      yield* exec(
        `INSERT INTO permission_requests (id, task_id, write_no, tool_name, input, status, kind, call_id, rule, created_at)
         VALUES ('r1', ?, 0, 'mcp__huntaway__test_block', '{}', 'pending', 'tool', 'p1', 'mcp__huntaway', '2026-11-12T00:00:00.000Z')`,
        agent.run.task_id,
      )
      yield* Effect.gen(function* () {
        const e = err(yield* call(agent, "c1", "test_block", { key: "k" }))
        assert.isTrue(e.startsWith("This test_block call was interrupted (the board's server restarted while it ran), so it isn't run again"), e)
        inc(e, "may or may not have taken effect")
        eq((yield* callRow("c1"))?.status, "done")
        yield* tools.release("w")
        deep(ok(yield* call(agent, "w1", "wait", { key: "w" })), { key: "w" })
        yield* tools.release("p")
        deep(ok(yield* call(agent, "p1", "test_block", { key: "p" })), { key: "p" })
      }).pipe(Effect.provide(TestMcpOver()))

      yield* exec("CREATE TRIGGER no_calls BEFORE INSERT ON mcp_calls BEGIN SELECT RAISE(ABORT, 'disk full'); END")
      const before = (yield* touched).length
      for (const _ of [1, 2]) {
        const e = err(yield* call(agent, "d1", "test_touch", { label: "child" }))
        assert.isTrue(e.startsWith("The board couldn't record this test_touch call, so it wasn't run (call it again)") && e.includes("disk full"), e)
      }
      eq((yield* touched).length, before)
      yield* exec("DROP TRIGGER no_calls")
      yield* exec("ALTER TABLE mcp_calls RENAME TO calls")
      inc(err(yield* call(agent, "d1", "test_touch", { label: "child" })), "couldn't record")
      eq((yield* touched).length, before)
      yield* exec("ALTER TABLE calls RENAME TO mcp_calls")
      ok(yield* call(agent, "d1", "test_touch", { label: "child" }))
      eq((yield* touched).at(-1), "child")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("validates arguments, host, defects, and ended or unknown runs", () =>
    Effect.gen(function* () {
      const agent = yield* fakeAgent()
      const hint = "If you haven't loaded this tool's schema (e.g. with ToolSearch), load it first."
      for (const [id, tool, args, expected] of [
        ["c1", "test_echo", { txt: "a" }, `test_echo has no argument "txt"; its arguments are n, text. ${hint}`],
        ["c2", "test_echo", {}, `test_echo needs text (its arguments are n, text). ${hint}`],
        ["c3", "test_echo", { text: "" }, `test_echo needs text (its arguments are n, text). ${hint}`],
        ["c4", "test_echo", null, `test_echo needs text (its arguments are n, text). ${hint}`],
        ["c5", "test_echo", ["a"], "test_echo's arguments must be an object"],
        ["c7b", "test_echo", { text: "a", host: "elsewhere" }, "no linked host named elsewhere"],
        ["c8", "no_such_tool", {}, "unknown tool no_such_tool"],
      ] as const)
        eq(err(yield* call(agent, id, tool, args)), expected, id)
      inc(err(yield* call(agent, "c6", "test_echo", { text: 5 })), "test_echo's arguments don't fit its schema")
      const { hostName } = yield* Identity
      deep(ok(yield* call(agent, "c7", "test_echo", { text: "a", host: hostName.toUpperCase() })), {
        text: "a",
        task: agent.run.task_id,
        profile: "p",
        mode: "default",
      })
      inc(err(yield* call(agent, "c9", "test_echo", { text: "die" })), "The board failed running test_echo")
      eq((yield* callRow("c9"))?.status, "done")

      yield* (yield* RunRepo).end(agent.run.id, Timestamp.make("2026-11-12T01:00:00.000Z"))
      for (const [id, tool, args] of [
        ["e1", "test_touch", { label: "x" }],
        ["e2", "test_echo", { text: "x" }],
        ["e3", "no_such_tool", {}],
      ] as const) {
        eq(err(yield* call(agent, id, tool, args)), RUN_ENDED(tool))
      }
      deep(yield* touched, [])
      const unknown = yield* (yield* ToolCalls).call({
        call_id: CallId.make("e4"),
        run: RunId.make("no-such-run"),
        server: "huntaway",
        tool: "test_echo",
        args: { text: "x" },
      })
      eq(err(unknown), "unknown run")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("enforces reviewer and plan-mode gates (task, project, and host default)", () =>
    Effect.gen(function* () {
      const rev = yield* fakeAgent()
      yield* exec("UPDATE tasks SET kind = 'review' WHERE id = ?", rev.run.task_id)
      eq(err(yield* call(rev, "r1", "test_touch", { label: "x" })), "test_touch isn't available to reviewers: they can only read the board and submit_review")
      deep(yield* touched, [])
      eq(echoed(yield* call(rev, "r2", "test_echo", { text: "read" })).text, "read")
      ok(yield* call(rev, "r3", "submit_test_review", {}))

      const agent = yield* fakeAgent()
      const refused =
        "test_touch isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only read the board, wait and request_user_input"
      yield* exec("UPDATE tasks SET permission_mode = 'plan' WHERE id = ?", agent.run.task_id)
      eq(err(yield* call(agent, "c1", "test_touch", { label: "x" })), refused)
      eq(echoed(yield* call(agent, "c2", "test_echo", { text: "read" })).mode, "plan")
      yield* exec("UPDATE tasks SET permission_mode = NULL WHERE id = ?", agent.run.task_id)
      ok(yield* call(agent, "c3", "test_touch", { label: "after" }))
      yield* exec(
        `INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, permission_mode, created_at)
         VALUES ('proj', 'p', 'Proj', 'PRO', '/tmp/x', '/tmp/s', '/tmp/w', 'plan', '2026-11-12T00:00:00.000Z')`,
      )
      yield* exec("UPDATE tasks SET project_id = 'proj' WHERE id = ?", agent.run.task_id)
      eq(err(yield* call(agent, "c4", "test_touch", { label: "x" })), refused)
      yield* exec("UPDATE projects SET permission_mode = NULL")
      yield* exec("INSERT INTO settings (key, value) VALUES ('default_permission_mode', 'plan')")
      eq(err(yield* call(agent, "c5", "test_touch", { label: "x" })), refused)
      deep(yield* touched, ["after"])
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("hooks notify on non-wait calls, and assistant approval rules block or ask", () =>
    withHooks((seen) =>
      Effect.gen(function* () {
        const [tools, rules, agent] = [yield* TestTools, yield* ApprovalRules, yield* fakeAgent()]
        ok(yield* call(agent, "c1", "test_echo", { text: "x" }))
        yield* tools.release("w")
        ok(yield* call(agent, "w1", "wait", { key: "w" }))
        err(yield* call(agent, "c2", "test_echo", {}))
        deep(yield* Ref.get(seen), ["made:c1"])

        const profile = ProfileId.make("p")
        yield* exec("UPDATE tasks SET task_type = 'assistant', permission_mode = 'bypassPermissions' WHERE id = ?", agent.run.task_id)
        yield* rules.set(profile, {
          rules: [
            { tool: "mcp__huntaway__test_touch", decision: "never" },
            { tool: "mcp__huntaway__wait", decision: "ask" },
          ],
        })
        assert.isTrue(err(yield* call(agent, "r1", "test_touch", { label: "x" })).startsWith(BLOCKED))
        deep(
          [yield* touched, (yield* rules.log({ profile_id: profile })).map((a) => [a.tool_name, a.outcome])],
          [[], [["mcp__huntaway__test_touch", "blocked"]]],
        )
        yield* tools.release("w2")
        ok(yield* call(agent, "w2", "wait", { key: "w2" }))
        deep(
          (yield* Ref.get(seen)).filter((entry) => entry.startsWith("ask:")),
          ["ask:w2:mcp__huntaway__wait"],
        )
        ok(yield* call(agent, "r2", "test_echo", { text: "x" }))
        yield* rules.set(profile, { rules: [{ tool: "mcp__issue_agent__test_echo", decision: "never" }] })
        assert.isTrue(err(yield* call(agent, "r3", "test_echo", { text: "x" })).startsWith(BLOCKED))
        ok(yield* call(yield* fakeAgent(), "r4", "test_echo", { text: "x" }))
      }),
    ),
  )

  it.effect("refuses ask rules without a permissions hook", () =>
    Effect.gen(function* () {
      const agent = yield* fakeAgent()
      yield* exec("UPDATE tasks SET task_type = 'assistant' WHERE id = ?", agent.run.task_id)
      yield* (yield* ApprovalRules).set(ProfileId.make("p"), { rules: [{ tool: "mcp__huntaway__test_touch", decision: "ask" }] })
      inc(err(yield* call(agent, "c1", "test_touch", { label: "x" })), "can't ask the user yet")
      deep(yield* touched, [])
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("prunes old calls in batches", () =>
    Effect.gen(function* () {
      const [calls, agent, ended] = [yield* ToolCalls, yield* fakeAgent(), yield* fakeAgent()]
      const old = "1969-12-31T22:00:00.000Z"
      yield* (yield* RunRepo).end(ended.run.id, Timestamp.make(old))
      const insert = (id: string, run: string) =>
        exec("INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, created_at) VALUES (?, ?, '', 'test_echo', '{}', 'done', ?)", id, run, old)
      yield* insert("live", agent.run.id)
      yield* insert("ended", ended.run.id)
      for (let i = 0; i < PRUNE_BATCH + 1; i++) yield* insert(`gone-${i}`, "no-such-run")
      eq(yield* calls.prune, PRUNE_BATCH + 2)
      const left = yield* Effect.flatMap(SqlClient.SqlClient, (sql) => sql<{ readonly id: string }>`SELECT id FROM mcp_calls`).pipe(Effect.orDie)
      deep(
        left.map((row) => row.id),
        ["live"],
      )
    }).pipe(Effect.provide(TestMcp())),
  )
})
