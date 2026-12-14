import { Context, Effect, FiberSet, Layer, Ref } from "effect"
import type { RunId } from "@huntaway/contracts"
import type { ToolAudience } from "@huntaway/shared"
import { controlResponse } from "../agents/claude/launch.ts"
import type { BoardManifest, ServedServers } from "../agents/claude/launch.ts"
import type { ControlRequestLine } from "../agents/claude/lines.ts"
import { classify, codexResponse } from "../agents/codex/requests.ts"
import type { Classified, CodexAnswer, CodexRequest } from "../agents/codex/requests.ts"
import { toJson } from "../platform/columns.ts"
import type { Run } from "./Run.ts"
import { RunDir } from "./RunDir.ts"

export type AgentRequestKind = "can_use_tool" | "mcp_message"
export type ControlRequest = ControlRequestLine
export type CodexRequestKind = "prompt" | "tool"

export interface AgentRequestHandler {
  readonly handle: (run: Run, request: ControlRequest) => Effect.Effect<void>
  readonly cancel: (run: Run, requestId: string) => Effect.Effect<void>
  readonly resume?: ((run: Run) => Effect.Effect<void>) | undefined
  readonly ended?: ((run: Run, idle: boolean) => Effect.Effect<void>) | undefined
}

export interface CodexRequestHandler<K extends CodexRequestKind> {
  readonly handle: (
    run: Run,
    request: CodexRequest,
    classified: Extract<Classified, { readonly _tag: K extends "prompt" ? "Prompt" : "Tool" }>,
  ) => Effect.Effect<void>
}

export interface BoardServersProvider {
  readonly manifest: (audience: ToolAudience) => Effect.Effect<BoardManifest>
  readonly served: Effect.Effect<ServedServers>
}

export const noBoardServers: BoardServersProvider = {
  manifest: () =>
    Effect.succeed({
      initializeResult: { protocolVersion: "2025-11-25", capabilities: { tools: {} }, serverInfo: { name: "huntaway", version: "0" } },
      toolsListResult: { tools: [] },
    }),
  served: Effect.succeed({ gh: false, desktop: false }),
}

export class AgentRequests extends Context.Service<AgentRequests>()("huntaway-server/runs/AgentRequests", {
  make: Effect.gen(function* () {
    const dir = yield* RunDir
    const handlers = yield* Ref.make<ReadonlyMap<AgentRequestKind, AgentRequestHandler>>(new Map())
    const servers = yield* Ref.make<BoardServersProvider>(noBoardServers)
    const working = yield* FiberSet.make()
    const codexHandlers = yield* Ref.make<{
      readonly prompt?: CodexRequestHandler<"prompt"> | undefined
      readonly tool?: CodexRequestHandler<"tool"> | undefined
    }>({})

    const respond = Effect.fnUntraced(function* (run: RunId, response: unknown) {
      const sent = yield* dir
        .appendInput(run, yield* controlResponse(response))
        .pipe(Effect.catch((e) => Effect.logWarning(`run=${run} answering the agent: ${e.reason}`).pipe(Effect.as(false))))
      if (!sent) yield* Effect.logWarning(`run=${run} the agent no longer takes input, so a request of its wasn't answered`)
      return sent
    })

    const respondCodex = Effect.fnUntraced(function* (run: RunId, id: string | number, answer: CodexAnswer) {
      const sent = yield* dir
        .appendInput(run, yield* codexResponse(id, answer))
        .pipe(Effect.catch((e) => Effect.logWarning(`run=${run} answering Codex: ${e.reason}`).pipe(Effect.as(false))))
      if (!sent) yield* Effect.logWarning(`run=${run} the agent no longer takes input, so Codex's request ${yield* toJson(id)} wasn't answered`)
      return sent
    })

    const forEachHandler = (label: string, run: (h: AgentRequestHandler) => Effect.Effect<void> | undefined) =>
      Effect.gen(function* () {
        for (const h of (yield* Ref.get(handlers)).values()) {
          const eff = run(h)
          if (eff !== undefined) yield* eff.pipe(Effect.catchCause((cause) => Effect.logError(label, cause)))
        }
      })

    return {
      registerCodex: <K extends CodexRequestKind>(kind: K, handler: CodexRequestHandler<K>) =>
        Ref.update(codexHandlers, (all) => ({ ...all, [kind]: handler })),
      handleCodex: Effect.fn("AgentRequests.handleCodex")(function* (run: Run, request: CodexRequest) {
        const classified = classify(request)
        const all = yield* Ref.get(codexHandlers)
        const refuse = (what: string) =>
          Effect.asVoid(respondCodex(run.id, request.id, { error: { code: -32601, message: `the board doesn't handle ${what} yet` } }))
        const bg = (work: Effect.Effect<void>) =>
          Effect.asVoid(
            FiberSet.run(working, work.pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} answering Codex's ${request.method}`, cause)))),
          )
        if (classified._tag === "Answer") yield* respondCodex(run.id, request.id, classified.answer)
        else if (classified._tag === "Prompt") yield* all.prompt === undefined ? refuse("approvals") : bg(all.prompt.handle(run, request, classified))
        else yield* all.tool === undefined ? refuse("the board's tools") : bg(all.tool.handle(run, request, classified))
      }),
      respondCodex,
      register: (kind: AgentRequestKind, handler: AgentRequestHandler) => Ref.update(handlers, (all) => new Map([...all, [kind, handler]])),
      provideServers: (provider: BoardServersProvider) => Ref.set(servers, provider),
      handle: Effect.fn("AgentRequests.handle")(function* (run: Run, request: ControlRequest) {
        const subtype = request.request.subtype
        const handler = subtype === "can_use_tool" || subtype === "mcp_message" ? (yield* Ref.get(handlers)).get(subtype) : undefined
        if (handler === undefined) {
          yield* respond(run.id, { subtype: "error", request_id: request.request_id, error: `the board doesn't handle ${yield* toJson(subtype)} requests` })
          return
        }
        yield* FiberSet.run(
          working,
          handler.handle(run, request).pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} answering request ${request.request_id}`, cause))),
        )
      }),
      cancel: Effect.fn("AgentRequests.cancel")(function* (run: Run, requestId: string) {
        yield* forEachHandler(`run=${run.id} cancelling request ${requestId}`, (h) => h.cancel(run, requestId))
      }),
      resume: Effect.fn("AgentRequests.resume")(function* (run: Run) {
        yield* forEachHandler(`run=${run.id} taking up its requests again`, (h) => h.resume?.(run))
      }),
      ended: Effect.fn("AgentRequests.ended")(function* (run: Run, idle: boolean) {
        yield* forEachHandler(`run=${run.id} letting its requests go`, (h) => h.ended?.(run, idle))
      }),
      respond,
      manifest: (audience: ToolAudience) => Effect.flatMap(Ref.get(servers), (s) => s.manifest(audience)),
      served: Effect.flatMap(Ref.get(servers), (s) => s.served),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
