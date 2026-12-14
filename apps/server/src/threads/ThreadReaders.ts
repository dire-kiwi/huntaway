import { Context, Effect, Layer } from "effect"
import type { ItemType, ProfileId, QuestionRequest, TaskId, Timestamp, ToolCall } from "@huntaway/contracts"
import { writeNoOf } from "./model.ts"
import type { Entry, WriteNo } from "./model.ts"
import { ThreadStore } from "./ThreadStore.ts"
import type { Scan } from "./ThreadStore.ts"

export type TurnEnd = "reply" | "compact" | "failed"
export interface UserReplies {
  readonly replies: ReadonlyArray<readonly [string | null, string]>
  readonly since: string | null
  readonly earlier: number
}

export interface UserMessageData {
  readonly text: string
  readonly auto?: boolean
  readonly from_agent?: boolean
  readonly user_text?: string
  readonly start?: boolean
  readonly routine?: boolean
  readonly review_round?: number
}

export interface ToolUseRecord {
  readonly call: { readonly type: "tool_use"; readonly id: string; readonly name: string; readonly input: unknown }
  readonly result: { readonly type: "tool_result"; readonly tool_use_id: string; readonly content: string; readonly is_error: boolean } | null
}

export interface OpenQuestion {
  readonly write_no: WriteNo
  readonly request: QuestionRequest
}

export const SAID: ReadonlyArray<ItemType> = ["user_message", "assistant_message", "turn_result", "notice"]
export const callIdOf = (e: Entry): string => e.meta.call_id ?? e.item.id
export const toolName = (t: ToolCall): string => (t.kind === "app" ? `mcp__app__${t.name}` : t.server !== undefined ? `mcp__${t.server}__${t.name}` : t.name)

export const userData = (e: Entry): UserMessageData => {
  const m = e.meta
  return {
    text: e.item.type === "user_message" ? e.item.text : "",
    ...(m.auto === undefined ? {} : { auto: m.auto }),
    ...(m.from_agent === undefined ? {} : { from_agent: m.from_agent }),
    ...(m.user_text === undefined ? {} : { user_text: m.user_text }),
    ...(m.start === undefined ? {} : { start: m.start }),
    ...(m.routine === undefined ? {} : { routine: m.routine }),
    ...(m.review_round === undefined ? {} : { review_round: m.review_round }),
  }
}

export const usersText = (e: Entry): string | null => {
  if (e.item.type !== "user_message" || e.meta.auto === true || e.meta.from_agent === true) return null
  const text = (e.meta.user_text ?? e.item.text).trim()
  return text === "" ? null : text
}

export type Said =
  | { readonly kind: "user"; readonly text: string | null; readonly pos: number }
  | { readonly kind: "agent"; readonly text: string }
  | { readonly kind: "ended"; readonly text: string | null; readonly pos: number }

export function* said(entries: Iterable<Entry>, ends = false): Generator<Said> {
  let agent: { readonly message: WriteNo | undefined; readonly texts: Array<string> } | null = null
  for (const e of entries) {
    const item = e.item
    if (agent !== null) {
      const m = writeNoOf(item.id)
      if (item.type === "assistant_message" && e.meta.from_result !== true && m !== undefined && m === agent.message) {
        agent.texts.push(item.text)
        continue
      }
      yield { kind: "agent", text: agent.texts.toReversed().join("\n") }
      agent = null
    }
    switch (item.type) {
      case "user_message":
        yield { kind: "user", text: usersText(e), pos: e.pos }
        break
      case "assistant_message":
        if (e.meta.from_result !== true) agent = { message: writeNoOf(item.id), texts: [item.text] }
        break
      case "turn_result": {
        const text = e.meta.result_text ?? ""
        if (text !== "" || ends) yield { kind: "ended", text: text === "" ? null : text, pos: e.pos }
        break
      }
      case "notice":
        if (item.level === "error" && item.code !== undefined && item.code !== "routine_report" && item.text !== "") yield { kind: "agent", text: item.text }
        break
      case "reasoning":
      case "tool_call":
      case "compaction":
        break
    }
  }
  if (agent !== null) yield { kind: "agent", text: agent.texts.toReversed().join("\n") }
}

export const lastAssistantTextOf = (entries: Iterable<Entry>): string | null => {
  for (const s of said(entries)) if (s.kind !== "user") return s.text
  return null
}

export const saidSinceAskedOf = (entries: Iterable<Entry>): string | null => {
  for (const s of said(entries)) return s.kind === "user" ? null : s.text
  return null
}

export const saidInTurnOf = (entries: Iterable<Entry>, end: number): string | null => {
  for (const s of said(entries, true)) {
    if (s.kind === "user") return null
    if (s.kind === "agent") return s.text
    if (s.pos !== end) return null
    if (s.text !== null) return s.text
  }
  return null
}

export const turnEndOf = (e: Entry): TurnEnd =>
  e.meta.compact === true ? "compact" : e.item.type === "turn_result" && e.item.ok && e.item.interrupted !== true ? "reply" : "failed"

export const userRepliesOf = (entries: Iterable<Entry>, limit: number | null): { readonly replies: UserReplies; readonly cut: number | null } => {
  const replies: Array<readonly [string | null, string]> = []
  let since: string | null = null
  let latest = true
  let pending: readonly [number, string] | null = null
  let cut: number | null = null
  for (const s of said(entries)) {
    if (s.kind === "user") {
      if (s.text === null) continue
      latest = false
      if (pending !== null) replies.push([null, pending[1]])
      pending = null
      if (limit !== null && replies.length >= limit) {
        cut = s.pos + 1
        break
      }
      pending = [s.pos, s.text]
    } else if (s.kind === "agent" && (latest || pending !== null)) {
      if (latest) {
        since = s.text
        latest = false
      } else if (pending !== null) {
        const [at, text] = pending
        pending = null
        replies.push([s.text, text])
        if (limit !== null && replies.length >= limit) {
          cut = at
          break
        }
      }
    }
  }
  if (pending !== null) replies.push([null, pending[1]])
  return { replies: { replies: replies.toReversed(), since, earlier: 0 }, cut }
}

const FIRST_READ = 64

export class ThreadReaders extends Context.Service<ThreadReaders>()("huntaway-server/threads/ThreadReaders", {
  make: Effect.gen(function* () {
    const store = yield* ThreadStore

    const scan = <A>(task: TaskId, where: Omit<Scan, "limit">, read: (entries: Iterable<Entry>) => A) =>
      Effect.gen(function* () {
        for (let limit = FIRST_READ; ; limit *= 4) {
          const rows = yield* store.newest(task, { ...where, limit })
          let past = false
          const entries: Iterable<Entry> = {
            *[Symbol.iterator]() {
              yield* rows
              past = true
            },
          }
          const result = read(entries)
          if (!past || rows.length < limit) return result
        }
      })
    const first = (task: TaskId, where: Omit<Scan, "limit">) => Effect.map(store.newest(task, { ...where, limit: 1 }), (rows) => rows[0] ?? null)
    const callWithId = (task: TaskId, id: string, ok: (t: ToolCall) => boolean) =>
      scan(task, { types: ["tool_call"], id }, (entries) => {
        for (const e of entries) if (e.item.type === "tool_call" && callIdOf(e) === id && ok(e.item)) return e
        return null
      })

    return {
      lastAssistantText: (task: TaskId) => scan(task, { types: SAID }, lastAssistantTextOf),
      saidSinceAsked: (task: TaskId) => scan(task, { types: SAID }, saidSinceAskedOf),
      saidInTurn: Effect.fnUntraced(function* (task: TaskId, n: WriteNo) {
        const end = yield* store.item(task, `legacy:${n}`)
        return end === null || end.item.type !== "turn_result" ? null : yield* scan(task, { types: SAID, upto: end.pos }, (e) => saidInTurnOf(e, end.pos))
      }),
      lastTurnEnd: Effect.fnUntraced(function* (task: TaskId) {
        const e = yield* first(task, { types: ["turn_result"] })
        const n = e === null ? undefined : writeNoOf(e.item.id)
        return e === null || n === undefined ? null : { write_no: n, end: turnEndOf(e) }
      }),
      userReplies: Effect.fnUntraced(function* (task: TaskId, limit: number | null): Effect.fn.Return<UserReplies> {
        const { replies, cut } = yield* scan(task, { types: SAID }, (e) => userRepliesOf(e, limit))
        if (cut === null) return replies
        const earlier = yield* scan(task, { types: ["user_message"], before: cut }, (entries) => {
          let n = 0
          for (const e of entries) if (usersText(e) !== null) n++
          return n
        })
        return { replies: replies.replies, since: replies.since, earlier }
      }),
      userWroteSince: (task: TaskId, since: Timestamp) =>
        scan(task, { types: ["user_message"], after: since }, (entries) => {
          for (const e of entries) if (e.meta.auto !== true && e.meta.from_agent !== true) return true
          return false
        }),
      userLastWrote: (task: TaskId) =>
        scan(task, { types: ["user_message"] }, (entries) => {
          for (const e of entries) if (e.meta.auto !== true && e.meta.from_agent !== true && e.meta.routine !== true) return e.created_at
          return null
        }),
      userMessagedSince: store.userMessagedSince,
      movedOn: store.userMessageAfter,
      firstUserMessage: store.firstUserMessage,
      userMessage: (task: TaskId, n: WriteNo) =>
        Effect.map(store.item(task, `legacy:${n}`), (e) => (e === null || e.item.type !== "user_message" ? null : userData(e))),
      lastUserMessage: (task: TaskId) => Effect.map(first(task, { types: ["user_message"] }), (e) => (e === null ? null : userData(e))),
      toolCallsSince: (task: TaskId, since: Timestamp | null) =>
        Effect.map(store.toolCallsSince(task, since), (entries) =>
          entries.flatMap((e): ReadonlyArray<ToolUseRecord> => {
            if (e.item.type !== "tool_call") return []
            const t = e.item
            const id = callIdOf(e)
            const result =
              t.result === undefined ? null : { type: "tool_result" as const, tool_use_id: id, content: t.result.content, is_error: t.status !== "completed" }
            return [{ call: { type: "tool_use", id, name: toolName(t), input: t.input }, result }]
          }),
        ),
      toolUse: Effect.fnUntraced(function* (task: TaskId, id: string) {
        const e = yield* callWithId(task, id, () => true)
        return e === null || e.item.type !== "tool_call" ? null : { name: toolName(e.item), input: e.item.input }
      }),
      subagentCall: Effect.fnUntraced(function* (task: TaskId, about: { readonly tool_use_id?: string | undefined; readonly task_id?: string | undefined }) {
        let id = about.tool_use_id ?? null
        if (id === null) {
          if (about.task_id === undefined) return null
          const started = yield* first(task, { types: ["tool_call"], subagentTask: about.task_id })
          if (started === null) return null
          id = callIdOf(started)
        }
        return (yield* callWithId(task, id, (t) => ["Agent", "Task"].includes(toolName(t)))) === null ? null : id
      }),
      userMessagesBetween: (profile: ProfileId, from: Timestamp, to: Timestamp) =>
        Effect.map(store.userMessagesBetween(profile, from, to), (rows) =>
          rows.map((r) => ({ at: r.entry.created_at, task_id: r.task_id, data: userData(r.entry) })),
        ),
      openQuestions: (task: TaskId) =>
        Effect.map(store.openQuestions(task), (rows) =>
          rows.flatMap((r): ReadonlyArray<OpenQuestion> => {
            const n = /^legacy:\d+$/.test(r.request.id) ? writeNoOf(r.request.id) : undefined
            return n === undefined || r.request.type !== "question" ? [] : [{ write_no: n, request: r.request }]
          }),
        ),
      asked: store.askedIn,
      unreadReports: (task: TaskId) => Effect.map(store.unreadReports(task), (entries) => entries.flatMap((e) => (e.item.type === "notice" ? [e.item] : []))),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type ThreadReadersShape = (typeof ThreadReaders)["Service"]
