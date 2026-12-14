import { Effect, FiberSet, Layer, Option, Schema } from "effect"
import type { RunId } from "@huntaway/contracts"
import { audienceOf, recordedAudience } from "@huntaway/shared"
import type { ToolAudience } from "@huntaway/shared"
import { INIT_PREFIX as INIT_PREFIX_, initializeLine, MCP_PROTOCOL } from "../../agents/claude/launch.ts"
import { toJson } from "../../platform/columns.ts"
import { AgentRequests } from "../../runs/AgentRequests.ts"
import { McpControl } from "../../runs/McpControl.ts"
import type { McpMessage } from "../../runs/McpControl.ts"
import type { Run } from "../../runs/Run.ts"
import { RunDir } from "../../runs/RunDir.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { callParams, cancelledId, METHOD_NOT_FOUND, mcpResponseLine, readMessage, rpcError, rpcResult, SavedControlCall } from "../jsonrpc.ts"
import type { RpcId, RpcResponse } from "../jsonrpc.ts"
import { McpCallRepo } from "../McpCallRepo.ts"
import { McpServers } from "../McpServers.ts"
import { BOARD_SERVER } from "../tool.ts"
import { controlCallId, ToolCalls } from "../ToolCalls.ts"

export { BOARD_TIMEOUT_MS, INIT_PREFIX, MCP_PROTOCOL as MANIFEST_PROTOCOL } from "../../agents/claude/launch.ts"

const SavedJson = Schema.fromJsonString(SavedControlCall)

export const McpControlLive = Layer.effect(
  McpControl,
  Effect.gen(function* () {
    const toolCalls = yield* ToolCalls
    const servers = yield* McpServers
    const calls = yield* McpCallRepo
    const dirs = yield* RunDir
    const tasks = yield* TaskRepo
    const fibers = yield* FiberSet.make()

    const answer = (run: Run, requestId: string, response: RpcResponse) =>
      Effect.gen(function* () {
        if (!(yield* dirs.appendInput(run.id, yield* mcpResponseLine(requestId, response))))
          yield* Effect.logWarning(`run=${run.id} the agent no longer takes input, so its ${requestId} wasn't answered`)
      }).pipe(Effect.catch((e) => Effect.logWarning(`run=${run.id} answering its ${requestId}: ${e.reason}`)))

    const audience = Effect.fnUntraced(function* (run: Run) {
      const settings = yield* dirs.mcpRun(run.id)
      if (settings !== null) return recordedAudience(settings)
      const task = yield* tasks.get(run.task_id)
      return task === null ? "thread" : audienceOf(task)
    })

    const cancelled = Effect.fnUntraced(function* (run: Run, id: RpcId) {
      for (const open of yield* calls.openOnOutput(run.id)) {
        const saved = Option.getOrUndefined(Schema.decodeOption(SavedJson)(open.args))
        if (saved !== undefined && saved.rpc_id === id && saved.codex === undefined) yield* toolCalls.cancel(run.id, open.id)
      }
    })

    const handle = Effect.fn("McpControl.handle")(function* (run: Run, request: McpMessage) {
      const message = readMessage(request.message)
      if (request.server_name !== BOARD_SERVER)
        return yield* answer(
          run,
          request.request_id,
          rpcError(
            message._tag === "Request" ? message.id : 0,
            METHOD_NOT_FOUND,
            `there's no MCP server ${yield* toJson(request.server_name ?? null)} in process`,
          ),
        )
      if (message._tag !== "Request") {
        const id = message._tag === "Notification" && message.method === "notifications/cancelled" ? cancelledId(message.params) : undefined
        if (id !== undefined) yield* cancelled(run, id)
        return yield* answer(run, request.request_id, rpcResult(0, {}))
      }
      if (message.method === "tools/call") {
        const { name, args } = callParams(message.params)
        return yield* FiberSet.run(
          fibers,
          toolCalls.call({
            call_id: controlCallId(run.id, request.request_id),
            run: run.id,
            server: BOARD_SERVER,
            tool: name,
            args,
            answer: { request_id: request.request_id, rpc_id: message.id },
          }),
        ).pipe(Effect.asVoid)
      }
      return yield* answer(run, request.request_id, yield* servers.answer(BOARD_SERVER, yield* audience(run), message))
    })

    const manifest = Effect.fnUntraced(function* (offered: ToolAudience) {
      return { initializeResult: servers.initializeResult(BOARD_SERVER, MCP_PROTOCOL), toolsListResult: { tools: yield* servers.tools(BOARD_SERVER, offered) } }
    })

    return McpControl.of({
      handle: (run, request) =>
        handle(run, request).pipe(
          Effect.catchCause((cause) => Effect.logError(`run=${run.id} handling MCP request ${request.request_id}`, cause)),
          Effect.annotateLogs({ module: "mcp" }),
        ),
      cancel: (run, requestId) => toolCalls.cancel(run.id, controlCallId(run.id, requestId)),
      manifest,
      initializeLine: Effect.fn("McpControl.initializeLine")(function* (run: RunId, offered: ToolAudience) {
        return yield* initializeLine(run, yield* manifest(offered))
      }),
      isInitializeResponse: (requestId) => requestId.startsWith(INIT_PREFIX_),
    })
  }),
)

export const McpControlRegistered = Layer.effectDiscard(
  Effect.gen(function* () {
    const control = yield* McpControl
    const requests = yield* AgentRequests
    const servers = yield* McpServers
    yield* requests.register("mcp_message", {
      handle: (run, line) =>
        line.request.subtype === "mcp_message" && "message" in line.request
          ? control.handle(run, { request_id: line.request_id, server_name: line.request.server_name, message: line.request.message })
          : Effect.void,
      cancel: (run, requestId) => control.cancel(run, requestId),
    })
    yield* requests.provideServers({
      manifest: control.manifest,
      served: Effect.map(
        Effect.all([servers.serves("desktop"), servers.serves("spaces"), servers.serves("browser"), servers.serves("settings"), servers.defined], {
          concurrency: 1,
        }),
        ([desktop, spaces, browser, settings, plugins]) => ({ gh: true, desktop, spaces, browser, settings, plugins }),
      ),
    })
  }),
)
