import { Context, Effect, FiberSet, Layer, Ref } from "effect"
import type { RunId } from "@huntaway/contracts"
import type { ToolAudience } from "@huntaway/shared"
import type { ControlRequestLine } from "../agents/claude/lines.ts"
import { controlResponse } from "../agents/claude/launch.ts"
import type { BoardManifest, ServedServers } from "../agents/claude/launch.ts"
import { classify, codexResponse } from "../agents/codex/requests.ts"
import type { Classified, CodexAnswer, CodexRequest } from "../agents/codex/requests.ts"
import { toJson } from "../platform/columns.ts"
import type { Run } from "./Run.ts"
import { RunDir } from "./RunDir.ts"

// What a run's agent asks the board on its output (docs/plan/07-agents.md, As built in 2.5; inventory 01, section 5,
// "Claude lines the server reads"): permission prompts (`can_use_tool`) and calls to the board's in-process MCP server
// (`mcp_message`), and their cancellations. The areas that answer them (`permissions/`, `mcp/`) are below `runs/` in the
// dependency order and their layers need `Runs` (a board tool sends a message to a task), so the runs area cannot
// depend on them: they register here when their layer is built, and the line handler hands each request to whoever
// registered for its kind. Likewise what the launch needs of the board's MCP servers: the manifest the `initialize`
// line gives Claude Code, and which of the board's HTTP servers this server serves.

/** The kinds of control request an area may answer. */
export type AgentRequestKind = "can_use_tool" | "mcp_message"

/** A control request from a run's output, decoded (`lines.ts`). */
export type ControlRequest = ControlRequestLine

/** An area's answerer for one kind of request. */
export interface AgentRequestHandler {
  /**
   * A request on `run`'s output. It may be read again after a restart (from the saved offset), and must then find
   * what it did the first time. It is run in the background: it may wait as long as it needs (for the user, say), and
   * answers on the run's input itself (`AgentRequests.respond`).
   */
  readonly handle: (run: Run, request: ControlRequest) => Effect.Effect<void>
  /** A `control_cancel_request`: the agent no longer wants request `requestId` answered. Every handler hears of it. */
  readonly cancel: (run: Run, requestId: string) => Effect.Effect<void>
  /**
   * After a restart, before the run's output is read again from its saved offset (which is past the requests already
   * read): take up again the requests of `run` still open. Every handler hears of it.
   */
  readonly resume?: ((run: Run) => Effect.Effect<void>) | undefined
  /**
   * `run` has ended: what it asked and nobody answered can't be answered now. `idle`: no later run has started on its
   * task (the old `expire_for_task`; else `expire_for_run`). Every handler hears of it.
   */
  readonly ended?: ((run: Run, idle: boolean) => Effect.Effect<void>) | undefined
}

/**
 * Codex's requests (5.2), as a Codex run's line handler read them (`agents/codex/requests.ts`): approvals and questions
 * (`prompt`, which `Permissions` answers) and the board's tools' calls (`tool`, the dynamic-tools transport's). Their
 * cancellations (`serverRequest/resolved`) go to every handler's `cancel` as request `codex:<id>`, and a re-attached
 * run's open ones to `resume`, as Claude's do.
 */
export type CodexRequestKind = "prompt" | "tool"

/** An area's answerer for one kind of Codex request. */
export interface CodexRequestHandler<K extends CodexRequestKind> {
  /** In the background, as `AgentRequestHandler.handle`: it answers on the run's input itself (`AgentRequests.respondCodex`). */
  readonly handle: (
    run: Run,
    request: CodexRequest,
    classified: Extract<Classified, { readonly _tag: K extends "prompt" ? "Prompt" : "Tool" }>,
  ) => Effect.Effect<void>
}

/** What the launch is told of the board's MCP servers. */
export interface BoardServersProvider {
  /** The board server's handshake, for the `initialize` line of a run's input: the tools `audience` is offered. */
  readonly manifest: (audience: ToolAudience) => Effect.Effect<BoardManifest>
  /** Which of the board's HTTP servers (gh, desktop, spaces, the plugins') this server serves. */
  readonly served: Effect.Effect<ServedServers>
}

/** Until the board's tools are registered: no tools, and no HTTP server but the board's own. */
export const noBoardServers: BoardServersProvider = {
  manifest: () =>
    Effect.succeed({
      initializeResult: { protocolVersion: "2025-11-25", capabilities: { tools: {} }, serverInfo: { name: "huntaway", version: "0" } },
      toolsListResult: { tools: [] },
    }),
  served: Effect.succeed({ gh: false, desktop: false }),
}

export interface AgentRequestsShape {
  /** An area answers this kind of request from now on (one that registers again replaces itself). */
  readonly register: (kind: AgentRequestKind, handler: AgentRequestHandler) => Effect.Effect<void>
  /** The board's MCP servers are described by `provider` from now on. */
  readonly provideServers: (provider: BoardServersProvider) => Effect.Effect<void>
  /**
   * A control request on `run`'s output: handed to the area registered for its kind, in the background. One nobody
   * answers (no area registered, or a kind the board doesn't handle) is answered with an error at once, so the agent
   * is never left waiting.
   */
  readonly handle: (run: Run, request: ControlRequest) => Effect.Effect<void>
  /** A `control_cancel_request` on `run`'s output. */
  readonly cancel: (run: Run, requestId: string) => Effect.Effect<void>
  /** After a restart, before `run` is followed again: every handler takes up its open requests. */
  readonly resume: (run: Run) => Effect.Effect<void>
  /** `run` has ended (`idle`: no later run has started): every handler lets its open requests go. */
  readonly ended: (run: Run, idle: boolean) => Effect.Effect<void>
  /** Answer a request on the run's input (`control_response`). False when the agent takes no input any more. */
  readonly respond: (run: RunId, response: unknown) => Effect.Effect<boolean>
  readonly manifest: (audience: ToolAudience) => Effect.Effect<BoardManifest>
  readonly served: Effect.Effect<ServedServers>
  /** An area answers this kind of Codex request from now on (5.2). */
  readonly registerCodex: <K extends CodexRequestKind>(kind: K, handler: CodexRequestHandler<K>) => Effect.Effect<void>
  /**
   * A request on a Codex run's output: one the board answers at once (a method it doesn't handle, a tool it doesn't
   * have, an elicitation it can't fill in) is answered here; the others go to the area registered for them, in the
   * background, or are refused when there is none.
   */
  readonly handleCodex: (run: Run, request: CodexRequest) => Effect.Effect<void>
  /** Answer Codex's request `id` on the run's input (`codex_response`). False when the agent takes no input any more. */
  readonly respondCodex: (run: RunId, id: string | number, answer: CodexAnswer) => Effect.Effect<boolean>
}

export class AgentRequests extends Context.Service<AgentRequests, AgentRequestsShape>()("huntaway-server/runs/AgentRequests") {
  static readonly layer = Layer.effect(
    AgentRequests,
    Effect.gen(function* () {
      const dir = yield* RunDir
      const handlers = yield* Ref.make<ReadonlyMap<AgentRequestKind, AgentRequestHandler>>(new Map())
      const servers = yield* Ref.make<BoardServersProvider>(noBoardServers)
      const working = yield* FiberSet.make()

      const respond = Effect.fnUntraced(function* (run: RunId, response: unknown) {
        const sent = yield* dir
          .appendInput(run, yield* controlResponse(response))
          .pipe(Effect.catch((e) => Effect.logWarning(`run=${run} answering the agent: ${e.reason}`).pipe(Effect.as(false))))
        if (!sent) yield* Effect.logWarning(`run=${run} the agent no longer takes input, so a request of its wasn't answered`)
        return sent
      })

      const handle = Effect.fn("AgentRequests.handle")(function* (run: Run, request: ControlRequest) {
        const subtype = request.request.subtype
        const handler = subtype === "can_use_tool" || subtype === "mcp_message" ? (yield* Ref.get(handlers)).get(subtype) : undefined
        if (handler === undefined) {
          const error = `the board doesn't handle ${yield* toJson(subtype)} requests`
          yield* respond(run.id, { subtype: "error", request_id: request.request_id, error })
          return
        }
        yield* FiberSet.run(
          working,
          handler.handle(run, request).pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} answering request ${request.request_id}`, cause))),
        )
      })

      // ---- Codex's requests (5.2) ----

      const codexHandlers = yield* Ref.make<{
        readonly prompt?: CodexRequestHandler<"prompt"> | undefined
        readonly tool?: CodexRequestHandler<"tool"> | undefined
      }>({})

      const respondCodex = Effect.fnUntraced(function* (run: RunId, id: string | number, answer: CodexAnswer) {
        const sent = yield* dir
          .appendInput(run, yield* codexResponse(id, answer))
          .pipe(Effect.catch((e) => Effect.logWarning(`run=${run} answering Codex: ${e.reason}`).pipe(Effect.as(false))))
        if (!sent) yield* Effect.logWarning(`run=${run} the agent no longer takes input, so Codex's request ${yield* toJson(id)} wasn't answered`)
        return sent
      })

      const handleCodex = Effect.fn("AgentRequests.handleCodex")(function* (run: Run, request: CodexRequest) {
        const classified = classify(request)
        const all = yield* Ref.get(codexHandlers)
        const refuse = (what: string) =>
          respondCodex(run.id, request.id, { error: { code: -32601, message: `the board doesn't handle ${what} yet` } }).pipe(Effect.asVoid)
        const background = (work: Effect.Effect<void>) =>
          FiberSet.run(working, work.pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} answering Codex's ${request.method}`, cause)))).pipe(
            Effect.asVoid,
          )
        if (classified._tag === "Answer") yield* respondCodex(run.id, request.id, classified.answer)
        else if (classified._tag === "Prompt") yield* all.prompt === undefined ? refuse("approvals") : background(all.prompt.handle(run, request, classified))
        else yield* all.tool === undefined ? refuse("the board's tools") : background(all.tool.handle(run, request, classified))
      })

      return AgentRequests.of({
        registerCodex: (kind, handler) => Ref.update(codexHandlers, (all) => ({ ...all, [kind]: handler })),
        handleCodex,
        respondCodex,
        register: (kind, handler) =>
          Ref.update(handlers, (all) => {
            const next = new Map(all)
            next.set(kind, handler)
            return next
          }),
        provideServers: (provider) => Ref.set(servers, provider),
        handle,
        cancel: Effect.fn("AgentRequests.cancel")(function* (run: Run, requestId: string) {
          for (const handler of (yield* Ref.get(handlers)).values()) {
            yield* handler.cancel(run, requestId).pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} cancelling request ${requestId}`, cause)))
          }
        }),
        resume: Effect.fn("AgentRequests.resume")(function* (run: Run) {
          for (const handler of (yield* Ref.get(handlers)).values()) {
            if (handler.resume === undefined) continue
            yield* handler.resume(run).pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} taking up its requests again`, cause)))
          }
        }),
        ended: Effect.fn("AgentRequests.ended")(function* (run: Run, idle: boolean) {
          for (const handler of (yield* Ref.get(handlers)).values()) {
            if (handler.ended === undefined) continue
            yield* handler.ended(run, idle).pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} letting its requests go`, cause)))
          }
        }),
        respond,
        manifest: (audience) => Effect.flatMap(Ref.get(servers), (s) => s.manifest(audience)),
        served: Effect.flatMap(Ref.get(servers), (s) => s.served),
      })
    }),
  )
}
