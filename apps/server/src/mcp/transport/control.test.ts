import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Ref, Schema } from "effect"
import { SqlClient } from "effect/sql"
import type { RunId } from "@huntaway/contracts"
import type { ToolAudience } from "@huntaway/shared"
import { fakeAgent, TestBoard, TestMcp, TestMcpOver, TestTools } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { toJson } from "../../platform/columns.ts"
import { McpControl } from "../../runs/McpControl.ts"
import { RunDir } from "../../runs/RunDir.ts"
import { McpHooks } from "../McpHooks.ts"
import { controlCallId, ToolCalls } from "../ToolCalls.ts"
import { deep, eq, inc } from "../tools/tests/board.ts"
import { BOARD_TIMEOUT_MS, MANIFEST_PROTOCOL } from "./control.ts"

const mcpMessage = (requestId: string, message: unknown, serverName: unknown = "huntaway") => ({ request_id: requestId, server_name: serverName, message })
const toolCall = (requestId: string, rpcId: number, name: string, args: unknown) =>
  mcpMessage(requestId, {
    jsonrpc: "2.0",
    id: rpcId,
    method: "tools/call",
    params: { name, arguments: args, _meta: { "claudecode/toolUseId": `toolu_${requestId}`, progressToken: rpcId } },
  })
const cancelled = (requestId: string, rpcId: number | string) =>
  mcpMessage(requestId, { jsonrpc: "2.0", method: "notifications/cancelled", params: { requestId: rpcId, reason: "AbortError: remote-cancel" } })

const McpResponse = Schema.Struct({
  jsonrpc: Schema.String,
  id: Schema.Union([Schema.String, Schema.Finite]),
  result: Schema.optional(Schema.Unknown),
  error: Schema.optional(Schema.Struct({ code: Schema.Finite, message: Schema.String })),
})
const ControlResponse = Schema.Struct({
  type: Schema.Literal("control_response"),
  response: Schema.Struct({ subtype: Schema.String, request_id: Schema.String, response: Schema.Struct({ mcp_response: McpResponse }) }),
})
const CallResult = Schema.Struct({
  content: Schema.Array(Schema.Struct({ type: Schema.String, text: Schema.String })),
  isError: Schema.optional(Schema.Boolean),
})
const ToolList = Schema.Struct({ tools: Schema.Array(Schema.Struct({ name: Schema.String })) })

const responses = (agent: FakeAgent) =>
  Effect.flatMap(agent.input, (lines) => Effect.forEach(lines, (line) => Schema.decodeUnknownEffect(ControlResponse)(line), { concurrency: 1 })).pipe(
    Effect.orDie,
    Effect.map((all) => all.map((r) => r.response)),
  )
const byId = (all: ReadonlyArray<(typeof ControlResponse.Type)["response"]>) => new Map(all.map((r) => [r.request_id, r.response.mcp_response]))
const said = (response: typeof McpResponse.Type | undefined): readonly [string, boolean] => {
  const result = response?.result
  return Schema.is(CallResult)(result) ? [result.content[0]?.text ?? "", result.isError === true] : assert.fail("not a tool's result")
}
const names = (result: unknown) => (Schema.is(ToolList)(result) ? result.tools.map((t) => t.name) : assert.fail("not a tool list"))
const touched = Effect.flatMap(TestTools, (tools) => tools.touched)
const callStatus = (run: RunId, request: string) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => sql<{ readonly status: string }>`SELECT status FROM mcp_calls WHERE id = ${controlCallId(run, request)}`).pipe(
    Effect.orDie,
    Effect.map((rows) => rows[0]?.status),
  )
const settled = (agent: FakeAgent, request: string, rpcId: number, tool: string, args: unknown) =>
  Effect.flatMap(ToolCalls, (calls) =>
    calls.call({
      call_id: controlCallId(agent.run.id, request),
      run: agent.run.id,
      server: "huntaway",
      tool,
      args,
      answer: { request_id: request, rpc_id: rpcId },
    }),
  )
const deliver = (agent: FakeAgent, request: string, rpcId: number, tool: string, args: unknown) =>
  Effect.andThen(
    Effect.flatMap(McpControl, (c) => c.handle(agent.run, toolCall(request, rpcId, tool, args))),
    settled(agent, request, rpcId, tool, args),
  )
const left = (agent: FakeAgent, request: string, rpcId: number, tool: string, args: unknown) =>
  Effect.gen(function* () {
    const saved = yield* toJson({ request_id: request, rpc_id: rpcId, arguments: args })
    yield* (yield* SqlClient.SqlClient)`INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, created_at)
      VALUES (${controlCallId(agent.run.id, request)}, ${agent.run.id}, ${agent.run.task_id}, ${tool}, ${saved}, 'executing', '2026-11-06T00:00:00Z')`
  }).pipe(Effect.orDie)
const recording = (seen: Ref.Ref<ReadonlyArray<string>>) =>
  Layer.succeed(
    McpHooks,
    McpHooks.of({ callMade: () => Effect.void, askRule: () => Effect.void, cancelled: (_run, id) => Ref.update(seen, (all) => [...all, id]) }),
  )

describe("McpControl", () => {
  it.effect("handles the handshake and initialize manifest, and restricts reviewers", () =>
    Effect.gen(function* () {
      const control = yield* McpControl
      const agent = yield* fakeAgent()
      for (const request of [
        mcpMessage("i1", { jsonrpc: "2.0", id: 0, method: "initialize", params: { protocolVersion: "2025-11-25", capabilities: {} } }),
        mcpMessage("i2", { jsonrpc: "2.0", method: "notifications/initialized" }),
        mcpMessage("i3", { jsonrpc: "2.0", id: 1, method: "tools/list" }),
        mcpMessage("i4", { jsonrpc: "2.0", id: 2, method: "ping" }),
        mcpMessage("i5", { jsonrpc: "2.0", id: 3, method: "tools/list" }, "other"),
      ])
        yield* control.handle(agent.run, request)
      const all = yield* responses(agent)
      deep(
        all.map((r) => [r.request_id, r.subtype]),
        [
          ["i1", "success"],
          ["i2", "success"],
          ["i3", "success"],
          ["i4", "success"],
          ["i5", "success"],
        ],
      )
      const answers = byId(all)
      const InitResult = Schema.Struct({ protocolVersion: Schema.String, serverInfo: Schema.Struct({ name: Schema.String }), instructions: Schema.String })
      const init = yield* Schema.decodeUnknownEffect(InitResult)(answers.get("i1")?.result).pipe(Effect.orDie)
      deep([answers.get("i1")?.id, init.serverInfo.name, init.protocolVersion], [0, "huntaway", "2025-11-25"])
      assert.match(init.instructions, /Huntaway board/)
      deep(
        [answers.get("i2"), answers.get("i4")],
        [
          { jsonrpc: "2.0", id: 0, result: {} },
          { jsonrpc: "2.0", id: 2, result: {} },
        ],
      )
      const listed = names(answers.get("i3")?.result)
      assert.isTrue(listed.includes("test_echo") && listed.includes("wait") && !listed.includes("submit_test_review"), listed.join())
      deep(answers.get("i5")?.error, { code: -32601, message: `there's no MCP server "other" in process` })
      eq((yield* (yield* SqlClient.SqlClient)<{ readonly n: number }>`SELECT COUNT(*) AS n FROM mcp_calls`.pipe(Effect.orDie))[0]?.n, 0)

      const Line = Schema.fromJsonString(
        Schema.Struct({
          type: Schema.String,
          request_id: Schema.String,
          request: Schema.Struct({
            subtype: Schema.String,
            sdkMcpServers: Schema.Array(Schema.String),
            sdkMcpServerConfigs: Schema.Struct({ huntaway: Schema.Struct({ timeout: Schema.Finite, disableAutoBackground: Schema.Boolean }) }),
            sdkMcpServerManifests: Schema.Struct({
              huntaway: Schema.Struct({ initializeResult: Schema.Struct({ protocolVersion: Schema.String }), toolsListResult: ToolList }),
            }),
          }),
        }),
      )
      const line = yield* Schema.decodeEffect(Line)(yield* control.initializeLine(agent.run.id, "thread")).pipe(Effect.orDie)
      deep(
        [line.type, line.request_id, line.request.subtype, line.request.sdkMcpServers],
        ["control_request", `huntaway-init-${agent.run.id}`, "initialize", ["huntaway"]],
      )
      deep(
        [line.request.sdkMcpServerConfigs.huntaway, line.request.sdkMcpServerManifests.huntaway.initializeResult.protocolVersion],
        [{ timeout: BOARD_TIMEOUT_MS, disableAutoBackground: true }, MANIFEST_PROTOCOL],
      )
      const toolsOf = (audience: ToolAudience) =>
        Effect.flatMap(control.initializeLine(agent.run.id, audience), (text) =>
          Schema.decodeEffect(Line)(text).pipe(
            Effect.orDie,
            Effect.map((d) => d.request.sdkMcpServerManifests.huntaway.toolsListResult.tools.map((t) => t.name)),
          ),
        )
      const [own, reviewer] = [yield* toolsOf("thread"), yield* toolsOf("review")]
      assert.isTrue(own.includes("test_touch") && !own.includes("submit_test_review"), own.join())
      assert.isTrue(reviewer.includes("submit_test_review") && !reviewer.includes("test_touch"), reviewer.join())
      deep([control.isInitializeResponse(`huntaway-init-${agent.run.id}`), control.isInitializeResponse("stop-1")], [true, false])

      const rev = yield* fakeAgent()
      yield* (yield* SqlClient.SqlClient)`UPDATE tasks SET kind = 'review' WHERE id = ${rev.run.task_id}`.pipe(Effect.orDie)
      yield* control.handle(rev.run, mcpMessage("l1", { jsonrpc: "2.0", id: 1, method: "tools/list" }))
      const revListed = names((yield* responses(rev))[0]?.response.mcp_response.result)
      assert.isTrue(revListed.includes("submit_test_review") && revListed.includes("test_echo") && !revListed.includes("test_touch"), revListed.join())
      yield* deliver(rev, "c1", 2, "test_touch", { label: "x" })
      const [text, error] = said((yield* responses(rev))[1]?.response.mcp_response)
      assert.isTrue(error && /isn't available to reviewers/.test(text), text)
      deep(yield* touched, [])
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("records calls, deduplicates re-reads, and returns argument errors", () =>
    Effect.gen(function* () {
      const [control, tools, agent] = [yield* McpControl, yield* TestTools, yield* fakeAgent()]
      yield* deliver(agent, "c1", 4, "test_echo", { text: "hi" })
      const [r] = yield* responses(agent)
      deep([r?.subtype, r?.request_id, r?.response.mcp_response.jsonrpc, r?.response.mcp_response.id], ["success", "c1", "2.0", 4])
      const [text, error] = said(r?.response.mcp_response)
      assert.isFalse(error, text)
      inc(text, agent.run.task_id)
      eq(yield* callStatus(agent.run.id, "c1"), "done")
      const row = yield* (yield* SqlClient.SqlClient)<{
        readonly args: string
        readonly task_id: string
      }>`SELECT args, task_id FROM mcp_calls WHERE id = ${controlCallId(agent.run.id, "c1")}`.pipe(Effect.orDie)
      deep(
        [yield* Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Unknown))(row[0]?.args).pipe(Effect.orDie), row[0]?.task_id],
        [{ request_id: "c1", rpc_id: 4, arguments: { text: "hi" } }, agent.run.task_id],
      )

      yield* deliver(agent, "c2", 5, "test_echo", { task: "x" })
      const [text2, error2] = said((yield* responses(agent))[1]?.response.mcp_response)
      assert.isTrue(error2 && text2.startsWith('Error: test_echo has no argument "task"'), text2)

      const a2 = yield* fakeAgent()
      yield* control.handle(a2.run, toolCall("b1", 7, "test_block", { key: "k" }))
      yield* tools.blocked("k")
      yield* control.handle(a2.run, toolCall("b1", 7, "test_block", { key: "k" }))
      yield* tools.release("k")
      yield* settled(a2, "b1", 7, "test_block", { key: "k" })
      yield* deliver(a2, "b1", 7, "test_block", { key: "k" })
      deep([(yield* responses(a2)).map((x) => x.request_id), yield* touched], [["b1"], ["block:k"]])
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("resumes cut-short calls and waits across restarts once only", () =>
    Effect.gen(function* () {
      const [tools, agent] = [yield* TestTools, yield* fakeAgent()]
      yield* left(agent, "c1", 11, "test_echo", { text: "again" })
      yield* left(agent, "c2", 12, "test_touch", { label: "twice?" })
      const resumed = Effect.gen(function* () {
        yield* (yield* ToolCalls).resume
        yield* settled(agent, "c1", 11, "test_echo", { text: "again" })
        yield* settled(agent, "c2", 12, "test_touch", { label: "twice?" })
      })
      yield* resumed
      const answers = byId(yield* responses(agent))
      eq(answers.get("c1")?.id, 11)
      inc(said(answers.get("c1"))[0], agent.run.task_id)
      eq(answers.get("c2")?.id, 12)
      const [text, error] = said(answers.get("c2"))
      assert.isTrue(error && /was interrupted/.test(text), text)
      deep([yield* touched, yield* callStatus(agent.run.id, "c1"), yield* callStatus(agent.run.id, "c2")], [[], "done", "done"])
      yield* resumed.pipe(Effect.provide(TestMcpOver()))
      eq((yield* responses(agent)).length, 2)

      const w = yield* fakeAgent()
      yield* left(w, "w1", 21, "wait", { key: "w" })
      yield* (yield* ToolCalls).resume
      yield* tools.blocked("w")
      deep(yield* responses(w), [])
      yield* tools.release("w")
      yield* settled(w, "w1", 21, "wait", { key: "w" })
      const [wr] = yield* responses(w)
      deep([wr?.response.mcp_response.id, said(wr?.response.mcp_response)[1]], [21, false])
      yield* (yield* ToolCalls).resume
      eq((yield* responses(w)).length, 1)
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("a board call Claude Code cancels ends unanswered", () =>
    Effect.flatMap(Ref.make<ReadonlyArray<string>>([]), (seen) =>
      Effect.gen(function* () {
        const [control, tools, agent] = [yield* McpControl, yield* TestTools, yield* fakeAgent()]
        yield* control.handle(agent.run, toolCall("w1", 3, "wait", { key: "w" }))
        yield* tools.blocked("w")
        yield* control.handle(agent.run, cancelled("n1", 4))
        yield* control.handle(agent.run, cancelled("n2", "3"))
        deep(
          [yield* Ref.get(seen), (yield* responses(agent)).map((r) => [r.request_id, r.response.mcp_response.result])],
          [
            [],
            [
              ["n1", {}],
              ["n2", {}],
            ],
          ],
        )
        yield* control.handle(agent.run, cancelled("n3", 3))
        deep(yield* Ref.get(seen), [controlCallId(agent.run.id, "w1")])
        yield* tools.release("w")
        yield* settled(agent, "w1", 3, "wait", { key: "w" })
        deep([(yield* responses(agent)).map((r) => r.request_id), yield* callStatus(agent.run.id, "w1")], [["n1", "n2", "n3"], "done"])

        yield* control.handle(agent.run, toolCall("w2", 5, "wait", { key: "w2" }))
        yield* tools.blocked("w2")
        yield* control.cancel(agent.run, "w2")
        assert.include(yield* Ref.get(seen), controlCallId(agent.run.id, "w2"))
        yield* tools.release("w2")
        yield* settled(agent, "w2", 5, "wait", { key: "w2" })
        eq((yield* responses(agent)).length, 3)
      }).pipe(Effect.provide(TestMcp(recording(seen)))),
    ),
  )

  it.effect("a call's answer is on the run's input before the call is recorded done", () =>
    Effect.flatMap(Ref.make<ReadonlyArray<string | undefined>>([]), (statuses) => {
      const watched = Layer.effect(
        RunDir,
        Effect.gen(function* () {
          const [dirs, sql] = [yield* RunDir, yield* SqlClient.SqlClient]
          return RunDir.of({
            ...dirs,
            appendInput: (run, line) =>
              sql<{ readonly status: string }>`SELECT status FROM mcp_calls WHERE run_id = ${run}`.pipe(
                Effect.orDie,
                Effect.flatMap((rows) => Ref.update(statuses, (all) => [...all, rows[0]?.status])),
                Effect.andThen(dirs.appendInput(run, line)),
              ),
          })
        }),
      )
      return Effect.gen(function* () {
        const agent = yield* fakeAgent()
        yield* deliver(agent, "c1", 1, "test_touch", { label: "x" })
        deep([yield* callStatus(agent.run.id, "c1"), yield* Ref.get(statuses)], ["done", ["executing"]])
      }).pipe(Effect.provide(TestMcpOver().pipe(Layer.provideMerge(watched), Layer.provideMerge(TestTools.layer), Layer.provideMerge(TestBoard()))))
    }),
  )
})
