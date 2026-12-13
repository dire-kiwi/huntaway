import { Effect } from "effect"
import { toJson } from "../../../platform/columns.ts"
import { isRecord } from "../../adapterSupport.ts"
import { field, strField } from "../items.ts"
import type { AppServer, Incoming } from "../rpc.ts"

export type Emit = (value: unknown) => Effect.Effect<void>

export const decline = (server: AppServer, msg: Incoming): Effect.Effect<void> => {
  const id = msg["id"] ?? null
  const method = strField(msg, "method") ?? ""
  switch (method) {
    case "item/commandExecution/requestApproval":
    case "item/fileChange/requestApproval":
      return server.respond(id, { decision: "decline" })
    case "item/permissions/requestApproval":
      return server.respond(id, { permissions: {}, scope: "turn" })
    case "mcpServer/elicitation/request":
      return server.respond(id, { action: "decline" })
    case "item/tool/requestUserInput":
      return server.respond(id, { answers: {} })
    case "item/tool/call":
      return server.respond(id, {
        contentItems: [{ type: "inputText", text: `The board's ${strField(field(msg, "params"), "tool") ?? ""} tool isn't available in this run.` }],
        success: false,
      })
    default:
      return server.respondError(id, `Method not supported by Huntaway: ${method}`)
  }
}

export interface Answer {
  readonly id: unknown
  readonly result?: unknown
  readonly error?: unknown
}

export const makeRequests = (server: AppServer, emit: Emit, board: boolean) => {
  const open = new Map<string, Incoming>()
  let answers = board
  return {
    asked: (msg: Incoming, item: unknown): Effect.Effect<void> =>
      Effect.suspend(() =>
        answers
          ? Effect.gen(function* () {
              open.set(yield* toJson(msg["id"] ?? null), msg)
              yield* emit(item !== null ? { ...msg, item } : msg)
            })
          : decline(server, msg),
      ),
    closed: (): Effect.Effect<void> =>
      Effect.suspend(() => {
        answers = false
        const left = [...open.values()]
        open.clear()
        return Effect.forEach(left, (msg) => decline(server, msg), { concurrency: 1, discard: true })
      }),
    answered: (r: Answer): Effect.Effect<void> =>
      Effect.gen(function* () {
        if (!open.delete(yield* toJson(r.id ?? null))) return
        if (r.error !== undefined) {
          const message = isRecord(r.error) && typeof r.error["message"] === "string" ? r.error["message"] : "the board couldn't answer this"
          yield* server.respondError(r.id, message)
        } else yield* server.respond(r.id, r.result ?? null)
      }),
    resolved: (msg: Incoming): Effect.Effect<void> =>
      Effect.gen(function* () {
        if (open.delete(yield* toJson(field(field(msg, "params"), "requestId")))) yield* emit(msg)
      }),
  }
}

export class ChildThreads {
  private readonly ids = new Set<string>()
  private dropped = false
  private readonly main: string

  constructor(main: string) {
    this.main = main
  }

  observe(msg: Incoming): void {
    const p = field(msg, "params")
    const item = field(p, "item")
    const ids = [strField(p, "threadId"), strField(field(p, "thread"), "id"), strField(item, "agentThreadId")]
    const receivers = field(item, "receiverThreadIds")
    if (Array.isArray(receivers)) for (const r of receivers) ids.push(typeof r === "string" ? r : null)
    for (const id of ids) if (id !== null && id !== this.main) this.ids.add(id)
    if (msg["method"] === "thread/closed") {
      const id = strField(p, "threadId")
      if (id !== null) this.ids.delete(id)
    }
  }

  drop(emit: Emit): Effect.Effect<void> {
    if (this.dropped) return Effect.void
    this.dropped = true
    return Effect.forEach([...this.ids].toSorted(), (id) => emit({ method: "thread/closed", params: { threadId: id } }), { concurrency: 1, discard: true })
  }
}
