import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, Layer, Queue, Redacted, Schema, Stream } from "effect"
import { Tool } from "effect/ai"
import { Base64Url } from "effect/encoding"
import { HttpClient, HttpClientRequest, HttpRouter } from "effect/http"
import type { HttpClientResponse } from "effect/http"
import { SqlClient } from "effect/sql"
import { Timestamp } from "@huntaway/contracts"
import { fakeAgent, TestBoard, TestMcp, TestMcpOver, TestTools } from "@huntaway/testing"
import type { McpRunSettings } from "../../agents/AgentDriver.ts"
import { Identity } from "../../platform/Identity.ts"
import { RunDir } from "../../runs/RunDir.ts"
import { RunRepo } from "../../runs/RunRepo.ts"
import { McpServers } from "../McpServers.ts"
import { toolArguments } from "../tool.ts"
import { deep, eq, inc } from "../tools/tests/board.ts"
import { McpHttpRoute, RETRY_MS } from "./http.ts"

const served = <ROut, E, R>(board: Layer.Layer<ROut, E, R>) =>
  HttpRouter.serve(McpHttpRoute, { disableListenLog: true, disableLogger: true }).pipe(Layer.provideMerge(NodeHttpServer.layerTest), Layer.provideMerge(board))

const running = (settings: Partial<McpRunSettings> = {}) =>
  Effect.gen(function* () {
    const agent = yield* fakeAgent()
    yield* (yield* RunDir)
      .writeMcpRun(agent.run.id, { cwd: "/tmp", github_account: null, review: false, in_process: false, desktop: false, ...settings })
      .pipe(Effect.orDie)
    const secret = yield* (yield* Identity).runSecret(agent.run.id)
    return { agent, secret, path: (server = "huntaway") => `/api/mcp/${agent.run.id}/${server}` }
  })

const send = (request: HttpClientRequest.HttpClientRequest) => Effect.flatMap(HttpClient.HttpClient, (client) => client.execute(request)).pipe(Effect.orDie)
const post = (path: string, secret: string, message: unknown, accept = "application/json, text/event-stream") =>
  send(
    HttpClientRequest.post(path).pipe(HttpClientRequest.setHeaders({ authorization: `Bearer ${secret}`, accept }), HttpClientRequest.bodyJsonUnsafe(message)),
  )
const reconnect = (path: string, secret: string, last: string) =>
  send(
    HttpClientRequest.get(path).pipe(HttpClientRequest.setHeaders({ authorization: `Bearer ${secret}`, accept: "text/event-stream", "last-event-id": last })),
  )

const rpc = (method: string, id?: number, params?: unknown) => ({
  jsonrpc: "2.0",
  ...(id === undefined ? {} : { id }),
  method,
  ...(params === undefined ? {} : { params }),
})
const rpcCall = (name: string, args: unknown, id = 1, meta?: unknown) =>
  rpc("tools/call", id, { name, arguments: args, ...(meta === undefined ? {} : { _meta: meta }) })
const sizeCall = (data: string) => rpcCall("size", { data }, 3)
const init = rpc("initialize", 1, { protocolVersion: "2025-11-25" })

const Response = Schema.Struct({
  jsonrpc: Schema.optional(Schema.String),
  id: Schema.optional(Schema.Unknown),
  method: Schema.optional(Schema.String),
  params: Schema.optional(Schema.Struct({ progressToken: Schema.Unknown, progress: Schema.Finite })),
  result: Schema.optional(Schema.Unknown),
  error: Schema.optional(Schema.Struct({ code: Schema.Finite, message: Schema.String })),
})
const body = (response: HttpClientResponse.HttpClientResponse) => Effect.flatMap(response.json, Schema.decodeUnknownEffect(Response)).pipe(Effect.orDie)
const CallResult = Schema.Struct({ content: Schema.Array(Schema.Struct({ text: Schema.String })), isError: Schema.optional(Schema.Boolean) })
const said = (result: unknown): readonly [string, boolean] =>
  Schema.is(CallResult)(result) ? [result.content[0]?.text ?? "", result.isError === true] : assert.fail("not a tool's result")
const ToolList = Schema.Struct({ tools: Schema.Array(Schema.Struct({ name: Schema.String })) })
const names = (result: unknown) => (Schema.is(ToolList)(result) ? result.tools.map((t) => t.name) : assert.fail("not a tool list"))
const listOf = (run: Effect.Success<ReturnType<typeof running>>, server = "huntaway", id = 1) =>
  Effect.flatMap(post(run.path(server), run.secret, rpc("tools/list", id)), (r) => Effect.map(body(r), (b) => names(b.result)))

interface SseEvent {
  readonly id?: string
  readonly event?: string
  readonly retry?: string
  readonly data: string
}
const withField = (event: SseEvent | null, line: string): SseEvent => {
  const i = line.indexOf(":")
  const [key, value] = i < 0 ? [line, ""] : [line.slice(0, i), line.slice(i + 1).replace(/^ /, "")]
  const base = event ?? { data: "" }
  return key === "data" ? { ...base, data: base.data + value } : key === "id" || key === "event" || key === "retry" ? { ...base, [key]: value } : base
}
const events = (response: HttpClientResponse.HttpClientResponse) =>
  Effect.gen(function* () {
    const queue = yield* Queue.unbounded<SseEvent>()
    const reading = yield* response.stream.pipe(
      Stream.decodeText(),
      Stream.splitLines,
      Stream.mapAccum(
        (): SseEvent | null => null,
        (ev, line): readonly [SseEvent | null, ReadonlyArray<SseEvent>] =>
          line === "" ? [null, ev === null ? [] : [ev]] : line.startsWith(":") ? [ev, []] : [withField(ev, line), []],
      ),
      Stream.runForEach((ev) => Queue.offer(queue, ev)),
      Effect.forkChild,
    )
    return { next: Queue.take(queue), close: Fiber.interrupt(reading) }
  })
const message = (event: SseEvent) => Schema.decodeEffect(Schema.fromJsonString(Response))(event.data).pipe(Effect.orDie)
const touched = Effect.flatMap(TestTools, (tools) => tools.touched)

describe("MCP over HTTP", () => {
  it.effect("enforces per-run secrets, server availability, and audience tool visibility (HE-164)", () =>
    Effect.gen(function* () {
      const identity = yield* Identity
      const [run, other] = [yield* running(), yield* running()]
      assert.notStrictEqual(run.secret, other.secret)
      eq(run.secret.length, 64)
      eq((yield* post(run.path(), run.secret, init)).status, 200)
      for (const secret of [other.secret, Redacted.value(identity.token), ""]) eq((yield* post(run.path(), secret, init)).status, 401, secret)
      deep([yield* identity.isRunSecret(run.agent.run.id, run.secret), yield* identity.isRunSecret(run.agent.run.id, other.secret)], [true, false])
      eq((yield* post(run.path("other"), run.secret, init)).status, 404)
      const bare = yield* fakeAgent()
      const bareRes = yield* post(`/api/mcp/${bare.run.id}/huntaway`, yield* identity.runSecret(bare.run.id), init)
      deep([bareRes.status, yield* bareRes.json], [404, { error: "unknown run" }])

      const inProcess = yield* running({ in_process: true })
      deep(
        [
          (yield* post(inProcess.path(), inProcess.secret, init)).status,
          (yield* post(inProcess.path(), inProcess.secret, rpcCall("test_echo", { text: "x" }, 2))).status,
          (yield* post(inProcess.path("gh"), inProcess.secret, init)).status,
          (yield* post(inProcess.path("desktop"), inProcess.secret, init)).status,
        ],
        [404, 404, 200, 404],
      )
      const desktop = yield* running({ desktop: true })
      const dRes = yield* post(desktop.path("desktop"), desktop.secret, rpc("tools/list", 1), "application/json")
      deep([dRes.status, names((yield* body(dRes)).result)], [200, []])

      const review = yield* running({ review: true })
      const reviewListed = yield* listOf(review)
      assert.isTrue(reviewListed.includes("submit_test_review") && !reviewListed.includes("test_touch"), reviewListed.join())

      eq((yield* post(run.path("settings"), run.secret, init)).status, 404)
      const regularTools = yield* listOf(run)
      for (const shown of ["list_tasks", "get_task", "list_projects", "get_project"]) assert.include(regularTools, shown)
      for (const hidden of "update_project create_project list_workflows create_workflow list_automations create_automation track_work request_connection suggest_task_actions".split(
        " ",
      )) {
        assert.notInclude(regularTools, hidden)
      }

      const asst = yield* running({ assistant: true, settings: true })
      const asstBoardTools = yield* listOf(asst)
      for (const shown of ["list_workflows", "list_automations", "track_work"]) assert.include(asstBoardTools, shown)
      for (const hidden of ["update_project", "create_project"]) assert.notInclude(asstBoardTools, hidden)
      const initRes = yield* body(yield* post(asst.path("settings"), asst.secret, init))
      const info = yield* Schema.decodeUnknownEffect(Schema.Struct({ serverInfo: Schema.Struct({ name: Schema.String }) }))(initRes.result).pipe(Effect.orDie)
      eq(info.serverInfo.name, "huntaway-settings")
      const settingsTools = yield* listOf(asst, "settings", 2)
      for (const shown of ["get_host_settings", "update_host_settings", "update_project", "create_project", "get_agent_tools"])
        assert.include(settingsTools, shown)
    }).pipe(Effect.provide(served(TestMcp()))),
  )

  it.effect("lists and calls the board's tools over SSE and JSON, and rejects ended runs", () =>
    Effect.gen(function* () {
      const run = yield* running()
      const answer = yield* body(yield* post(run.path(), run.secret, init))
      const InitResult = Schema.Struct({ protocolVersion: Schema.String, serverInfo: Schema.Struct({ name: Schema.String }) })
      const result = yield* Schema.decodeUnknownEffect(InitResult)(answer.result).pipe(Effect.orDie)
      deep([result.protocolVersion, result.serverInfo.name], ["2025-11-25", "huntaway"])
      const auth = { authorization: `Bearer ${run.secret}` }
      deep(
        [
          (yield* post(run.path(), run.secret, rpc("notifications/initialized"))).status,
          (yield* send(HttpClientRequest.get(run.path()).pipe(HttpClientRequest.setHeaders({ ...auth, accept: "text/event-stream" })))).status,
          (yield* send(HttpClientRequest.delete(run.path()).pipe(HttpClientRequest.setHeaders(auth)))).status,
          (yield* post(run.path(), run.secret, [rpc("ping", 1)])).status,
        ],
        [202, 405, 405, 400],
      )
      const bad = yield* send(HttpClientRequest.post(run.path()).pipe(HttpClientRequest.setHeaders(auth), HttpClientRequest.bodyText("{", "application/json")))
      deep([bad.status, (yield* body(bad)).error?.code], [400, -32700])
      eq((yield* body(yield* post(run.path(), run.secret, rpc("server/discover", 2)))).error?.code, -32601)
      const listed = yield* listOf(run, "huntaway", 3)
      assert.isTrue(listed.includes("test_touch") && !listed.includes("submit_test_review"), listed.join())

      const response = yield* post(run.path(), run.secret, rpcCall("test_echo", { text: "hi" }, 4))
      eq(response.headers["content-type"], "text/event-stream")
      const stream = yield* events(response)
      const prime = yield* stream.next
      deep([prime.data, prime.retry], ["", String(RETRY_MS)])
      assert.isTrue(prime.id !== undefined && prime.id.startsWith("huntaway."))
      const last = yield* stream.next
      eq(last.event, "message")
      const v = yield* message(last)
      const [text, error] = said(v.result)
      deep([v.id, error], [4, false])
      inc(text, run.agent.run.task_id)
      const rows = yield* Effect.flatMap(SqlClient.SqlClient, (sql) => sql<{ readonly run_id: string }>`SELECT run_id FROM mcp_calls`).pipe(Effect.orDie)
      deep(
        rows.map((r) => r.run_id),
        [run.agent.run.id],
      )

      const plain = yield* body(yield* post(run.path(), run.secret, rpcCall("test_echo", { text: "plain" }, 5), "application/json"))
      inc(said(plain.result)[0], '"text": "plain"')

      yield* (yield* RunRepo).end(run.agent.run.id, Timestamp.make("2026-11-12T00:00:00.000Z"))
      for (const [server, tool, args] of [
        ["gh", "git_push", {}],
        ["huntaway", "test_touch", { label: "x" }],
      ] as const) {
        const [t, errFlag] = said((yield* body(yield* post(run.path(server), run.secret, rpcCall(tool, args), "application/json"))).result)
        assert.isTrue(errFlag && t.includes("has ended on the board"), `${server}: ${t}`)
      }
      deep(yield* touched, [])
    }).pipe(Effect.provide(served(TestMcp()))),
  )

  it.effect("resumes broken streams with progress, and refuses unknown or other runs' event ids", () =>
    Effect.gen(function* () {
      const tools = yield* TestTools
      const [run, other] = [yield* running(), yield* running()]
      const first = yield* events(yield* post(run.path(), run.secret, rpcCall("test_block", { key: "k" }, 7, { progressToken: 3 })))
      const last = (yield* first.next).id ?? assert.fail("no event id")
      const progress = yield* message(yield* first.next)
      deep([progress.method, progress.params?.progressToken], ["notifications/progress", 3])
      yield* tools.blocked("k")
      yield* first.close

      const again = yield* events(yield* reconnect(run.path(), run.secret, last))
      eq((yield* again.next).id, last)
      const note = yield* message(yield* again.next)
      eq(note.method, "notifications/progress")
      assert.isTrue((note.params?.progress ?? -1) >= (progress.params?.progress ?? 0))
      yield* tools.release("k")
      const answer = yield* message(yield* again.next)
      deep([answer.id, said(answer.result), yield* touched], [7, ['{\n  "key": "k"\n}', false], ["block:k"]])

      const third = yield* events(yield* reconnect(run.path(), run.secret, last))
      yield* third.next
      yield* third.next
      deep([said((yield* message(yield* third.next)).result), yield* touched], [['{\n  "key": "k"\n}', false], ["block:k"]])

      const never = yield* events(yield* reconnect(run.path(), run.secret, `huntaway.c0.${Base64Url.encode("9")}`))
      yield* never.next
      const v = yield* message(yield* never.next)
      const [text, error] = said(v.result)
      assert.isTrue(v.id === 9 && error && text.includes("wasn't run"), text)

      const stream = yield* events(yield* post(run.path(), run.secret, rpcCall("wait", { key: "w" }, 7)))
      const wLast = (yield* stream.next).id ?? assert.fail("no event id")
      yield* tools.blocked("w")
      eq((yield* reconnect(other.path(), other.secret, wLast)).status, 404)
      for (const bad of [wLast, "nonsense"]) eq((yield* reconnect(run.path("gh"), run.secret, bad)).status, 404, bad)
      yield* tools.release("w")
    }).pipe(Effect.provide(served(TestMcp()))),
  )

  it.effect("a call cut short by a restart carries on when the client reconnects, if it can", () =>
    Effect.gen(function* () {
      const tools = yield* TestTools
      const run = yield* running()
      const post_ = (name: string, key: string) =>
        Effect.gen(function* () {
          const stream = yield* events(yield* post(run.path(), run.secret, rpcCall(name, { key }, 9)))
          const id = (yield* stream.next).id ?? assert.fail("no event id")
          yield* tools.blocked(key)
          yield* stream.close
          return id
        })
      const [waitId, blockId] = yield* Effect.all([post_("wait", "w"), post_("test_block", "b")], { concurrency: 1 }).pipe(
        Effect.provide(served(TestMcpOver())),
      )
      yield* Effect.gen(function* () {
        const resumed = yield* events(yield* reconnect(run.path(), run.secret, waitId))
        yield* resumed.next
        yield* tools.release("w")
        deep(said((yield* message(yield* resumed.next)).result), ['{\n  "key": "w"\n}', false])
        const lost = yield* events(yield* reconnect(run.path(), run.secret, blockId))
        yield* lost.next
        const [text, error] = said((yield* message(yield* lost.next)).result)
        assert.isTrue(error && text.includes("was interrupted"), text)
        deep(yield* touched, ["block:b"])
      }).pipe(Effect.provide(served(TestMcpOver())))
    }).pipe(Effect.provide(Layer.provideMerge(TestTools.layer, TestBoard()))),
  )

  it.effect("a run reaches a plugin's server whatever has its board tools, with a body up to the plugin's limit", () =>
    Effect.gen(function* () {
      const servers = yield* McpServers
      const size = Tool.make("size", { parameters: Schema.Struct({ data: Schema.String }), success: Schema.Finite })
      yield* servers.define("big", {
        title: "big",
        instructions: () => Effect.succeed(null),
        offers: () => Effect.succeed(true),
        preApproved: true,
        maxRequestBytes: 64 << 20,
      })
      yield* servers.add("big", [{ tool: size, args: toolArguments(size), run: (args) => Effect.succeed(String(args["data"]).length) }])
      const run = yield* running({ in_process: true })
      eq((yield* post(run.path("big"), "nope", sizeCall("x"))).status, 401)
      const big = yield* post(run.path("big"), run.secret, sizeCall("A".repeat(40 << 20)), "application/json")
      deep([big.status, said((yield* body(big)).result)], [200, [String(40 << 20), false]])
      assert.notStrictEqual((yield* post(run.path("gh"), run.secret, sizeCall("A".repeat(40 << 20)), "application/json")).status, 200)
    }).pipe(Effect.provide(served(TestMcp()))),
  )
})
