import { Effect, FileSystem, Option, Queue, Random } from "effect"
import type { Cause, Scope, Stream } from "effect"
import type { ChildProcessSpawner } from "effect/process"
import { toJson } from "../../../platform/columns.ts"
import { forwardUntilNull, inputOf, isRecord, parseJson, readAdapterInput, replayUserMessage } from "../../adapterSupport.ts"
import type { AdapterInput } from "../../adapterSupport.ts"
import { field, strField } from "../../codex/items.ts"
import {
  answerPermission,
  askPermission,
  cancelled,
  endTurn,
  initialState,
  markSubagentWatched,
  modelLine,
  outcomeFor,
  rejected,
  resolvedLine,
  settle,
  startTurn,
  threadStarted,
  update,
  warning,
} from "../map.ts"
import type { AcpState, Pending, Step, TurnEnd } from "../map.ts"
import { decodePermission, decodePrompt, sessionUpdate } from "../protocol.ts"
import type { SessionUpdate } from "../protocol.ts"
import { acpAgent, INVALID_PARAMS } from "../rpc.ts"
import type { AgentMessage } from "../rpc.ts"
import { currentModel, fullAccess } from "../session.ts"
import { specFromJson } from "../spec.ts"
import { INVOKE_SUBAGENT, MANAGE_SUBAGENTS, SEND_MESSAGE, parseSubagentInput } from "../subagents.ts"
import type { AdapterError } from "./setup.ts"
import { agentServers, applySettings, errorText, exitedReason, fail, initialize, openSession, redactor, redactStrings, refuse } from "./setup.ts"
import { makeSubagentWatcher } from "./subagents.ts"

export { inputOf }

export interface AdapterIo {
  readonly stdin: Stream.Stream<Uint8Array, unknown>
  readonly writeLine: (line: string) => Effect.Effect<void>
  readonly warn: (text: string) => Effect.Effect<void>
  readonly version: string
  readonly exe: string | null
  /** Candidate `.gemini` home folders where Antigravity writes `brain/<id>/.system_generated/logs/transcript.jsonl`. */
  readonly transcriptHomes?: ReadonlyArray<string> | undefined
}

const CANCEL_GRACE = "10 seconds"
export const AGENT_ENV: Readonly<Record<string, string>> = { BROWSER: "true" }

type Event =
  | { readonly k: "agent"; readonly v: AgentMessage | null }
  | { readonly k: "line"; readonly v: AdapterInput | null }
  | { readonly k: "grace"; readonly turn: string }
  | { readonly k: "subagents" }

const makeSeed = Effect.gen(function* () {
  const a = yield* Random.nextIntBetween(0, 2 ** 31)
  const b = yield* Random.nextIntBetween(0, 2 ** 31)
  return `${a.toString(36)}${b.toString(36)}`
})

const asIs = (text: string) => text

export const runAdapter = (
  specPath: string,
  io: AdapterIo,
): Effect.Effect<void, AdapterError, FileSystem.FileSystem | ChildProcessSpawner.ChildProcessSpawner | Scope.Scope> => {
  let redact = asIs
  return Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const emit = (lines: ReadonlyArray<unknown>) =>
      Effect.forEach(lines, (l) => Effect.flatMap(toJson(redactStrings(redact, l)), io.writeLine), { concurrency: 1, discard: true })
    const raw = yield* fs.readFileString(specPath).pipe(Effect.mapError((e) => fail(`reading acp.json: ${e.message}`)))
    const spec = specFromJson(parseJson(raw))
    if (spec === null) return yield* fail("acp.json isn't a run's spec")
    redact = redactor(spec.mcp_servers)

    const { prompt, inputs } = yield* readAdapterInput(io.stdin, spec.input, () => fail("the run's input didn't start with the prompt"))

    const agent = yield* acpAgent({ program: spec.program, args: spec.args, cwd: spec.cwd, env: AGENT_ENV, onStderr: (line) => io.warn(redact(line)) })
    const init = yield* initialize(agent, io.version)
    const mcp = agentServers(spec.mcp_servers, init.agentCapabilities?.mcpCapabilities?.http === true, io.exe)
    const opened = yield* openSession(agent, init, spec, mcp.servers)
    const sessionId = opened.sessionId
    const seed = yield* makeSeed
    let state: AcpState = initialState(
      seed,
      sessionId,
      spec.mcp_servers.map((s) => s.name),
    )
    const subagents = yield* makeSubagentWatcher({ fs, seed, sessionId, homes: io.transcriptHomes ?? [] })
    if (!opened.fresh) yield* subagents.seedExisting
    yield* emit([threadStarted(state), ...opened.warnings, ...mcp.warnings.map(warning)])
    const settings = yield* applySettings(agent, opened, spec)
    yield* emit([...settings.warnings, modelLine(state, currentModel(settings.session) ?? spec.model ?? "")])

    const board = spec.input && spec.requests_on_output
    const allows = fullAccess(spec.mode)
    const step = (s: Step) => {
      state = s.state
      return emit(s.lines)
    }
    const replay = (id: string, text: string) => emit([replayUserMessage(id, text)])

    let promptId: number | null = null
    let cancelling = false
    const pending = new Map<number, Pending>()
    const start = (text: string) =>
      Effect.gen(function* () {
        yield* step(startTurn(state))
        cancelling = false
        promptId = yield* agent.send("session/prompt", { sessionId, prompt: [{ type: "text", text }] })
      })
    const dropPending = Effect.suspend(() => {
      const left = [...pending.values()]
      pending.clear()
      return Effect.forEach(left, (p) => Effect.andThen(agent.respond(p.acpId, cancelled), emit([resolvedLine(state, p)])), { concurrency: 1, discard: true })
    })

    const first = opened.fresh && spec.system_prompt.trim() !== "" ? `${spec.system_prompt.trim()}\n\n${prompt}` : prompt
    yield* start(first)
    let held: Array<readonly [string, string]> = []
    let inputOpen = spec.input
    const events = yield* Queue.unbounded<Event, Cause.Done>()
    yield* forwardUntilNull(agent.next, events, (v): Event => ({ k: "agent", v }))
    if (spec.input) yield* forwardUntilNull(Queue.take(inputs).pipe(Effect.orElseSucceed(() => null)), events, (v): Event => ({ k: "line", v }))

    const onPermission = (m: AgentMessage & { readonly _tag: "Request" }) =>
      Effect.gen(function* () {
        const req = Option.getOrUndefined(decodePermission(m.params))
        if (req === undefined) return yield* agent.respondError(m.id, INVALID_PARAMS, "session/request_permission's params aren't ACP's")
        if (cancelling) return yield* agent.respond(m.id, cancelled)
        const asked = askPermission(state, m.id, req)
        if (board && inputOpen) {
          pending.set(asked.pending.id, asked.pending)
          return yield* step(asked)
        }
        const p = asked.pending
        const outcome = p.question ? cancelled : outcomeFor(p, allows ? "allow" : "reject")
        state = !p.question && !allows ? rejected(asked.state, p.toolCallId) : asked.state
        yield* emit(asked.lines.filter((l) => !("id" in l)))
        return yield* agent.respond(m.id, outcome)
      })

    const pollSubagents = Effect.gen(function* () {
      const res = yield* subagents.poll
      for (const link of res.linked) state = markSubagentWatched(state, link.toolCallId, link.conversationId)
      if (res.lines.length > 0) yield* emit(res.lines)
    })

    let pollingSubagents = false
    const ensureSubagentPolling = Effect.gen(function* () {
      if (pollingSubagents || (yield* subagents.pollInterval) === null) return
      pollingSubagents = true
      yield* Effect.gen(function* () {
        while (true) {
          const interval = yield* subagents.pollInterval
          if (interval === null) break
          yield* Effect.sleep(interval)
          yield* Queue.offer(events, { k: "subagents" })
        }
        pollingSubagents = false
      }).pipe(Effect.forkScoped)
    })

    const onSessionUpdate = (u: SessionUpdate) =>
      Effect.gen(function* () {
        if (u._tag === "ToolCall" || u._tag === "ToolCallUpdate") {
          const prev = state.tools.get(u.fields.toolCallId)
          if (prev?.done !== true) {
            const name = (u.fields.name ?? prev?.fields.name ?? "").trim()
            const status = u.fields.status ?? prev?.fields.status
            const rawInput = u.fields.rawInput ?? prev?.fields.rawInput
            if (name === INVOKE_SUBAGENT && status === "completed") {
              const fallback = `${seed}:sub:${u.fields.toolCallId}`
              const reg = yield* subagents.registerSpawn(u.fields.toolCallId, fallback, parseSubagentInput(rawInput))
              for (const link of reg.others) state = markSubagentWatched(state, link.toolCallId, link.conversationId)
              const enriched: SessionUpdate =
                reg.conversationId !== null && (u.fields.rawOutput === undefined || u.fields.rawOutput === null)
                  ? { _tag: u._tag, fields: { ...u.fields, rawOutput: { conversationId: reg.conversationId } } }
                  : u
              yield* step(update(state, enriched))
              if (reg.conversationId !== null) state = markSubagentWatched(state, u.fields.toolCallId, reg.conversationId)
              yield* pollSubagents
              yield* ensureSubagentPolling
              return
            }
            if (name === SEND_MESSAGE && status === "completed") {
              yield* step(update(state, u))
              const recipient = isRecord(rawInput) ? (strField(rawInput, "Recipient") ?? strField(rawInput, "recipient")) : null
              if (recipient !== null) {
                yield* subagents.wake(recipient)
                yield* ensureSubagentPolling
              }
              return
            }
            if (name === MANAGE_SUBAGENTS && status === "completed") {
              yield* step(update(state, u))
              if (isRecord(rawInput)) {
                const action = strField(rawInput, "Action") ?? strField(rawInput, "action")
                if (action === "kill_all") {
                  yield* pollSubagents
                  const closed = yield* subagents.markKilled("all")
                  if (closed.length > 0) yield* emit(closed)
                } else if (action === "kill" && Array.isArray(rawInput["ConversationIds"])) {
                  const ids = rawInput["ConversationIds"].filter((x: unknown): x is string => typeof x === "string")
                  if (ids.length > 0) {
                    yield* pollSubagents
                    const closed = yield* subagents.markKilled(ids)
                    if (closed.length > 0) yield* emit(closed)
                  }
                }
              }
              return
            }
          }
        }
        yield* step(update(state, u))
      })

    const drainSubagents = (outcome: "normal" | "failed") =>
      Effect.gen(function* () {
        const remaining = yield* subagents.finish(outcome)
        for (const link of remaining.linked) state = markSubagentWatched(state, link.toolCallId, link.conversationId)
        if (remaining.lines.length > 0) yield* emit(remaining.lines)
      })
    const finish = Effect.andThen(
      drainSubagents("normal"),
      Effect.suspend(() => step(settle(state))),
    )

    while (true) {
      const got = yield* Queue.take(events).pipe(Effect.orElseSucceed((): Event => ({ k: "agent", v: null })))
      if (got.k === "subagents") {
        yield* pollSubagents
        continue
      }
      if (got.k === "grace") {
        if (state.turnId !== got.turn) continue
        yield* agent.kill
        yield* pollSubagents
        yield* step(endTurn(state, { _tag: "Stopped", stopReason: "cancelled", usage: null }))
        yield* emit([warning("The agent didn't stop within 10 seconds of being cancelled, so it was stopped.")])
        if (held.length > 0) {
          const n = held.length
          yield* emit([
            warning(
              `${n === 1 ? "A message" : `${n} messages`} sent during the turn ${n === 1 ? "wasn't" : "weren't"} given to the agent, as it was stopped: send ${n === 1 ? "it" : "them"} again.`,
            ),
          ])
        }
        return yield* finish
      }
      if (got.k === "agent") {
        const m = got.v
        if (m === null) {
          const reason = yield* exitedReason(agent, state.turnId !== null ? "before the turn ended" : "while the run was waiting for input")
          yield* dropPending
          yield* drainSubagents("failed")
          if (state.turnId !== null) yield* step(endTurn(state, { _tag: "Failed", message: reason }))
          else yield* step(settle(state))
          return yield* fail(reason)
        }
        if (m._tag === "Response") {
          if (m.id !== promptId) continue
          promptId = null
          const end: TurnEnd =
            m.error !== null
              ? cancelling
                ? { _tag: "Stopped", stopReason: "cancelled", usage: null }
                : { _tag: "Failed", message: m.error.message }
              : Option.match(decodePrompt(m.result), {
                  onNone: (): TurnEnd => ({ _tag: "Stopped", stopReason: "end_turn", usage: null }),
                  onSome: (r): TurnEnd => ({ _tag: "Stopped", stopReason: r.stopReason ?? "end_turn", usage: r.usage ?? null }),
                })
          yield* dropPending
          yield* pollSubagents
          yield* step(endTurn(state, end))
          if (held.length > 0) {
            const taken = held
            held = []
            yield* start(taken.map(([, t]) => t).join("\n\n"))
            for (const [id, text] of taken) yield* replay(id, text)
          } else if (!inputOpen) return yield* finish
        } else if (m._tag === "Notification") {
          if (m.method !== "session/update") continue
          const of = strField(m.params, "sessionId")
          if (of !== null && of !== sessionId) continue
          const u = Option.getOrUndefined(sessionUpdate(field(m.params, "update")))
          if (u === undefined) yield* io.warn(`skipping a session/update the adapter couldn't read: ${yield* toJson(m.params)}`)
          else yield* onSessionUpdate(u)
        } else if (m.method === "session/request_permission") {
          yield* onPermission(m)
        } else yield* refuse(agent, m)
        continue
      }
      const line = got.v
      if (line === null) {
        inputOpen = false
        const left = [...pending.values()]
        pending.clear()
        for (const p of left) {
          if (!p.question) state = rejected(state, p.toolCallId)
          yield* agent.respond(p.acpId, p.question ? cancelled : outcomeFor(p, "reject"))
        }
        if (state.turnId === null) return yield* finish
      } else if (line.type === "response") {
        const p = typeof line.id === "number" ? pending.get(line.id) : undefined
        if (p === undefined) continue
        pending.delete(p.id)
        const a = answerPermission(state, p, line)
        state = a.state
        yield* agent.respond(p.acpId, a.outcome)
      } else if (line.type === "user") {
        if (state.turnId !== null) held.push([line.id, line.text])
        else {
          yield* start(line.text)
          yield* replay(line.id, line.text)
        }
      } else if (state.turnId !== null && !cancelling) {
        cancelling = true
        yield* agent.notify("session/cancel", { sessionId })
        yield* dropPending
        const turn = state.turnId
        yield* Effect.sleep(CANCEL_GRACE).pipe(Effect.andThen(Queue.offer(events, { k: "grace", turn })), Effect.forkScoped)
      }
    }
  }).pipe(
    Effect.catchTags({
      AcpError: (e) => Effect.fail(fail(errorText(e))),
      SignInRequired: (e) => Effect.fail(fail(e.reason)),
    }),
    Effect.mapError((e) => fail(redact(e.reason))),
  )
}
