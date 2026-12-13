import { Effect, FileSystem, Option, Path, Queue, Schema } from "effect"
import type { Cause, Scope, Stream } from "effect"
import type { ChildProcessSpawner } from "effect/process"
import { toJson } from "../../../platform/columns.ts"
import { expandHome, forwardUntilNull, isRecord, parseJson, readAdapterInput, replayUserMessage } from "../../adapterSupport.ts"
import type { AdapterInput } from "../../adapterSupport.ts"
import { BOARD_SERVER } from "../../claude/access.ts"
import { BOARD_TOOLS_METHOD, field, MODEL_METHOD, ownThread, strField } from "../items.ts"
import { KEPT_METHODS } from "../lines.ts"
import { appServer, errorText } from "../rpc.ts"
import type { AppServer, AppServerError, Incoming } from "../rpc.ts"
import { codexServer, mcpServerConfig } from "../servers.ts"
import { REVIEW_PROFILE, specFromJson, threadParams, usesProfile } from "../spec.ts"
import type { CodexSpec } from "../spec.ts"
import { ChildThreads, makeRequests } from "./requests.ts"
import type { Emit } from "./requests.ts"

export const KEEP: ReadonlyArray<string> = KEPT_METHODS

export class AdapterError extends Schema.TaggedError<AdapterError, { readonly brand: unique symbol }>()("AdapterError", { reason: Schema.String }) {}

export interface AdapterIo {
  readonly stdin: Stream.Stream<Uint8Array, unknown>
  readonly writeLine: (line: string) => Effect.Effect<void>
  readonly warn: (text: string) => Effect.Effect<void>
  readonly program: string
  readonly home: string
  readonly version: string
}

const fail = (reason: string) => new AdapterError({ reason })
const failWith = (what: string) => (e: AppServerError) => fail(`${what}: ${errorText(e)}`)
const asAdapter = (e: AppServerError) => fail(errorText(e))

type Event = { readonly k: "msg"; readonly v: Incoming | null } | { readonly k: "line"; readonly v: AdapterInput | null }

const startThread = (server: AppServer, params: Readonly<Record<string, unknown>>, tools: unknown, board: unknown, emit: Emit) =>
  Effect.gen(function* () {
    if (tools === null) return yield* server.request("thread/start", params)
    const first = yield* Effect.result(server.request("thread/start", { ...params, dynamicTools: [tools] }))
    if (first._tag === "Success") return first.success
    const said = errorText(first.failure)
    if (!/dynamic.?tools|experimental|unknown field/iu.test(said)) return yield* first.failure
    const how = board !== undefined ? "they're on the board's MCP server instead" : "the agent hasn't them"
    yield* emit({ method: "warning", params: { message: `This Codex doesn't take the board's tools as dynamic tools (${said}), so ${how}.` } })
    yield* emit({ method: BOARD_TOOLS_METHOD, params: { dynamic: false } })
    if (board === undefined) return yield* server.request("thread/start", params)
    const config = isRecord(params["config"]) ? params["config"] : {}
    const servers = isRecord(config["mcp_servers"]) ? config["mcp_servers"] : {}
    return yield* server.request("thread/start", { ...params, config: { ...config, mcp_servers: { ...servers, [BOARD_SERVER]: board } } })
  })

const startTurn = (server: AppServer, thread: string, spec: CodexSpec, model: string | null, readOnly: boolean, text: string) =>
  Effect.gen(function* () {
    const turn: Record<string, unknown> = { threadId: thread, input: [{ type: "text", text, text_elements: [] }], summary: "detailed" }
    if (spec.effort !== null) turn["effort"] = spec.effort
    if (readOnly) turn["sandboxPolicy"] = { type: "readOnly" }
    if (spec.plan && model !== null) turn["collaborationMode"] = { mode: "plan", settings: { model, reasoning_effort: spec.effort } }
    const r = yield* server.request("turn/start", turn).pipe(Effect.mapError(asAdapter))
    const id = strField(field(r, "turn"), "id")
    if (id === null) return yield* fail("turn/start returned no turn id")
    return id
  })

export const runAdapter = (
  specPath: string,
  io: AdapterIo,
): Effect.Effect<void, AdapterError, FileSystem.FileSystem | Path.Path | ChildProcessSpawner.ChildProcessSpawner | Scope.Scope> =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const emit: Emit = (value) => Effect.flatMap(toJson(value), io.writeLine)
    const raw = yield* fs.readFileString(specPath).pipe(Effect.mapError((e) => fail(`reading codex.json: ${e.message}`)))
    const spec = specFromJson(parseJson(raw))
    if (spec === null) return yield* fail("codex.json isn't a run's spec")
    const mcpRaw = yield* fs.readFileString(path.join(path.dirname(specPath), "mcp.json")).pipe(Effect.mapError((e) => fail(`reading mcp.json: ${e.message}`)))
    const mcpJson = parseJson(mcpRaw)

    const { prompt, inputs } = yield* readAdapterInput(io.stdin, spec.input, () => fail("the run's input didn't start with the prompt"))

    const servers: Record<string, unknown> = {}
    const all = isRecord(mcpJson) && isRecord(mcpJson["mcpServers"]) ? mcpJson["mcpServers"] : {}
    for (const name of Object.keys(all).toSorted()) {
      const entry = all[name]
      const cfg = mcpServerConfig(name, entry, spec.approved_mcp_servers.includes(name), spec.disabled_mcp_tools[name] ?? [], spec.review_waits)
      if (cfg === null) {
        const type = strField(entry, "type")
        if (type !== null && !["stdio", "http", "streamable-http"].includes(type))
          yield* io.warn(`skipping MCP server ${name}: Codex doesn't support ${type} servers`)
        continue
      }
      const held = spec.approval_rules === undefined ? cfg : codexServer(spec.approval_rules, name, cfg)
      if (held !== null) servers[name] = held
    }
    const cwd = expandHome(spec.cwd, io.home)
    const server = yield* appServer({ program: io.program, overrides: spec.config_overrides ?? [], cwd, stderr: "inherit" }).pipe(Effect.mapError(asAdapter))
    const requests = makeRequests(server, emit, spec.requests_on_output && spec.input)
    let children: ChildThreads | null = null
    yield* Effect.addFinalizer(() => Effect.suspend(() => children?.drop(emit) ?? Effect.void))

    yield* server.initialize(io.version).pipe(Effect.mapError(asAdapter))
    if (spec.skills_dir !== null) {
      yield* server
        .request("skills/extraRoots/set", { extraRoots: [spec.skills_dir] })
        .pipe(Effect.catch((e) => io.warn(`couldn't add the project's skills: ${errorText(e)}`)))
    }

    const fresh = spec.thread_id === null
    const board = fresh && spec.board_tools !== null ? servers[BOARD_SERVER] : undefined
    if (fresh && spec.board_tools !== null) Reflect.deleteProperty(servers, BOARD_SERVER)
    const params = threadParams(spec, cwd, servers)
    const started: unknown =
      spec.thread_id !== null
        ? yield* server.request("thread/resume", { ...params, threadId: spec.thread_id, excludeTurns: true })
        : yield* startThread(server, params, spec.board_tools, board, emit)
    const threadId = strField(field(started, "thread"), "id")
    if (threadId === null) return yield* fail("no thread id")
    if (spec.revert_before_turn !== undefined && spec.thread_id !== null) {
      yield* server
        .request("thread/revert", { threadId, beforeTurnId: spec.revert_before_turn })
        .pipe(Effect.mapError(failWith("couldn't take the conversation back to before the turn a rewind went back to")))
    }
    const readOnly = usesProfile(spec) && strField(field(started, "activePermissionProfile"), "id") !== REVIEW_PROFILE
    if (readOnly) yield* io.warn(`codex didn't take the ${REVIEW_PROFILE} permission profile, so the sandbox is read-only`)
    if (fresh) yield* emit({ method: "thread/started", params: { thread: { id: threadId } } })

    const items = new Map<string, unknown>()
    const kids = new ChildThreads(threadId)
    children = kids
    const onIncoming = (msg: Incoming) =>
      Effect.gen(function* () {
        kids.observe(msg)
        const method = strField(msg, "method") ?? ""
        const p = field(msg, "params")
        if ("id" in msg) {
          const itemId = strField(p, "itemId")
          yield* requests.asked(msg, itemId !== null ? (items.get(itemId) ?? null) : null)
          return true
        }
        if (method === "item/started") {
          const item = field(p, "item")
          const id = strField(item, "id")
          if (id !== null) items.set(id, item)
        }
        if (method === "serverRequest/resolved") yield* requests.resolved(msg)
        else if (KEEP.includes(method)) yield* emit(msg)
        return false
      })

    if (spec.compact) {
      yield* server.request("thread/compact/start", { threadId }).pipe(Effect.mapError(asAdapter))
      while (true) {
        const msg = yield* server.next
        if (msg === null) break
        if (yield* onIncoming(msg)) continue
        const method = strField(msg, "method")
        if ((method === "turn/completed" || method === "thread/compacted") && ownThread(field(msg, "params"), threadId)) return yield* Effect.void
      }
      return yield* fail("codex app-server exited before compacting the conversation")
    }

    const model = spec.model ?? strField(started, "model")
    if (model !== null) yield* emit({ method: MODEL_METHOD, params: { threadId, model } })
    const start = (text: string) => startTurn(server, threadId, spec, model, readOnly, text)
    const replay = (id: string, text: string) => emit(replayUserMessage(id, text))

    let turnId: string | null = yield* start(prompt)
    let steered: Array<readonly [string, string]> = []
    let inputOpen = spec.input
    const events = yield* Queue.unbounded<Event, Cause.Done>()
    yield* forwardUntilNull(server.next, events, (v): Event => ({ k: "msg", v }))
    if (spec.input) yield* forwardUntilNull(Queue.take(inputs).pipe(Effect.orElseSucceed(() => null)), events, (v): Event => ({ k: "line", v }))

    while (true) {
      const got = yield* Queue.take(events).pipe(Effect.orElseSucceed((): Event => ({ k: "msg", v: null })))
      if (got.k === "msg") {
        const msg = got.v
        if (msg === null) {
          const status = Option.getOrNull(yield* server.exited.pipe(Effect.timeoutOption("1 second")))
          return yield* fail(`codex app-server exited before the turn ended${status !== null ? ` (${status})` : ""}`)
        }
        const method = strField(msg, "method") ?? ""
        const p = field(msg, "params")
        if (method === "item/started" && ownThread(p, threadId) && strField(field(p, "item"), "type") !== "userMessage") {
          const taken = steered
          steered = []
          for (const [id, text] of taken) yield* replay(id, text)
        }
        if (yield* onIncoming(msg)) continue
        if (method === "turn/completed" && ownThread(p, threadId) && turnId !== null && strField(field(p, "turn"), "id") === turnId) {
          turnId = null
          if (steered.length > 0) {
            const taken = steered
            steered = []
            turnId = yield* start(taken.map(([, t]) => t).join("\n\n"))
            for (const [id, text] of taken) yield* replay(id, text)
          } else if (!inputOpen) return yield* Effect.void
        }
        continue
      }
      const line = got.v
      if (line === null) {
        inputOpen = false
        yield* requests.closed()
        if (turnId === null) return yield* Effect.void
      } else if (line.type === "response") {
        yield* requests.answered(line)
      } else if (line.type === "user") {
        if (turnId !== null) {
          const steer = { threadId, expectedTurnId: turnId, clientUserMessageId: line.id, input: [{ type: "text", text: line.text, text_elements: [] }] }
          yield* server.request("turn/steer", steer).pipe(Effect.catch((e) => io.warn(`steering failed, sending it as the next turn: ${errorText(e)}`)))
          steered.push([line.id, line.text])
        } else {
          turnId = yield* start(line.text)
          yield* replay(line.id, line.text)
        }
      } else if (turnId !== null) {
        yield* server.request("turn/interrupt", { threadId, turnId }).pipe(Effect.catch((e) => io.warn(`interrupting the turn failed: ${errorText(e)}`)))
      }
    }
  }).pipe(Effect.catchTag("AppServerError", (e) => Effect.fail(asAdapter(e))))
