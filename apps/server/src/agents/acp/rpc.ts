import { Effect, Queue, Ref, Schema, Stream } from "effect"
import type { Cause, Scope } from "effect"
import { ChildProcess } from "effect/process"
import type { ChildProcessSpawner } from "effect/process"
import { isRecord, parseJson, startStdioRpc } from "../adapterSupport.ts"

export class AcpError extends Schema.TaggedError<AcpError, { readonly brand: unique symbol }>()("AcpError", {
  method: Schema.String,
  code: Schema.NullOr(Schema.Finite),
  reason: Schema.String,
}) {}

export type AgentMessage =
  | { readonly _tag: "Notification"; readonly method: string; readonly params: unknown }
  | { readonly _tag: "Request"; readonly id: unknown; readonly method: string; readonly params: unknown }
  | {
      readonly _tag: "Response"
      readonly id: number
      readonly result: unknown
      readonly error: { readonly code: number | null; readonly message: string } | null
    }

export interface AcpAgentOptions {
  readonly program: string
  readonly args: ReadonlyArray<string>
  readonly cwd: string
  readonly env?: Readonly<Record<string, string | undefined>> | undefined
  readonly onStderr: (line: string) => Effect.Effect<void>
}

export interface AcpAgent {
  readonly send: (method: string, params: unknown) => Effect.Effect<number>
  readonly notify: (method: string, params: unknown) => Effect.Effect<void>
  readonly next: Effect.Effect<AgentMessage | null>
  readonly respond: (id: unknown, result: unknown) => Effect.Effect<void>
  readonly respondError: (id: unknown, code: number, message: string) => Effect.Effect<void>
  readonly stderrTail: Effect.Effect<string>
  readonly exited: Effect.Effect<string>
  readonly kill: Effect.Effect<void>
}

// Watchdog kills the agent's process group when fd 3 closes (however the adapter exits).
export const LAUNCH = `(read -r _ <&3; kill -KILL 0) </dev/null >/dev/null 2>&1 & exec 3<&-; exec "$0" "$@"`

const EXIT_GRACE = "3 seconds"
const KILL_AFTER = "2 seconds"
const TAIL_LINES = 20

const messageOf = (line: string): AgentMessage | null => {
  const v = parseJson(line)
  if (!isRecord(v)) return null
  const method = v["method"]
  if (typeof method === "string") {
    return "id" in v && v["id"] !== null && v["id"] !== undefined
      ? { _tag: "Request", id: v["id"], method, params: v["params"] ?? null }
      : { _tag: "Notification", method, params: v["params"] ?? null }
  }
  const id = v["id"]
  if (typeof id !== "number") return null
  const error = v["error"]
  if (error !== undefined && error !== null) {
    const code = isRecord(error) && typeof error["code"] === "number" ? error["code"] : null
    const message = isRecord(error) && typeof error["message"] === "string" ? error["message"] : "request failed"
    return { _tag: "Response", id, result: null, error: { code, message } }
  }
  return { _tag: "Response", id, result: v["result"] ?? null, error: null }
}

export const acpAgent = Effect.fnUntraced(function* (
  options: AcpAgentOptions,
): Effect.fn.Return<AcpAgent, AcpError, Scope.Scope | ChildProcessSpawner.ChildProcessSpawner> {
  const incoming = yield* Queue.unbounded<AgentMessage, Cause.Done>()
  const tail = yield* Ref.make<ReadonlyArray<string>>([])
  const stderrLine = (line: string) =>
    Effect.andThen(
      Ref.update(tail, (t) => [...t, line].slice(-TAIL_LINES)),
      options.onStderr(line),
    )

  const proc = yield* startStdioRpc({
    makeCommand: (stdin) =>
      ChildProcess.make("sh", ["-c", LAUNCH, options.program, ...options.args], {
        cwd: options.cwd,
        env: options.env ?? {},
        extendEnv: true,
        detached: true,
        killSignal: "SIGTERM",
        forceKillAfter: KILL_AFTER,
        stdin,
        stdout: "pipe",
        stderr: "pipe",
        additionalFds: { fd3: { type: "input", stream: Stream.never } },
      }),
    onSpawnError: (message) => new AcpError({ method: "", code: null, reason: `failed to start ${options.program}: ${message}` }),
    onLine: (line) => {
      const m = messageOf(line)
      return m !== null ? Queue.offer(incoming, m) : line.trim() === "" ? Effect.void : stderrLine(line)
    },
    onStderrLine: stderrLine,
    onStdoutEnd: Queue.end(incoming),
    // Wait briefly after closing stdin so agents (e.g. Antigravity) flush session state before group kill.
    finalize: ({ endWrites, exited, interruptReader }) =>
      endWrites.pipe(Effect.andThen(Effect.timeoutOption(exited, EXIT_GRACE)), Effect.andThen(interruptReader)),
  })

  return {
    send: (method, params) =>
      Effect.gen(function* () {
        const id = yield* Ref.getAndUpdate(proc.nextId, (n) => n + 1)
        yield* proc.write({ jsonrpc: "2.0", id, method, params })
        return id
      }),
    notify: (method, params) => Effect.asVoid(proc.write({ jsonrpc: "2.0", method, params })),
    next: Queue.take(incoming).pipe(Effect.orElseSucceed(() => null)),
    respond: (id, result) => Effect.asVoid(proc.write({ jsonrpc: "2.0", id, result })),
    respondError: (id, code, message) => Effect.asVoid(proc.write({ jsonrpc: "2.0", id, error: { code, message } })),
    stderrTail: Effect.map(Ref.get(tail), (t) => t.join("\n")),
    exited: proc.exited,
    kill: Effect.ignore(proc.handle.kill({ killSignal: "SIGKILL" })),
  }
})

export const METHOD_NOT_FOUND = -32601
export const INVALID_PARAMS = -32602
