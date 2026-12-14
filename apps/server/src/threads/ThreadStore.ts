import { Context, DateTime, Effect, Layer, Schema } from "effect"
import { SqlClient } from "effect/sql"
import type { SqlError } from "effect/sql"
import { Item, patched, SavedEvent, TaskId, ThreadRequest, Timestamp, UnknownEvent } from "@huntaway/contracts"
import type { ItemPage, ItemType, NewEvent, ProfileId, Snapshot } from "@huntaway/contracts"
import { exec, idList, JsonColumn, NullableText, rowsOf, toJson } from "../platform/columns.ts"
import { ItemMeta, WriteNo } from "./model.ts"
import type { Entry, ItemMetas, StoredRequest } from "./model.ts"

export const KEEP_DAYS = 1
export type StoredEvent = SavedEvent | UnknownEvent
export type ThreadState = Omit<Snapshot, "thread">

export interface AppendOptions {
  readonly at: Timestamp
  readonly writeNo?: WriteNo | undefined
  readonly metas?: ItemMetas | undefined
}

export interface Scan {
  readonly types: ReadonlyArray<ItemType>
  readonly limit: number
  readonly upto?: number | undefined
  readonly before?: number | undefined
  readonly after?: Timestamp | undefined
  readonly id?: string | undefined
  readonly subagentTask?: string | undefined
}

export interface ProfileUserMessage {
  readonly task_id: TaskId
  readonly entry: Entry
}

export const ItemRow = Schema.Struct({
  pos: Schema.Int,
  write_no: Schema.NullOr(WriteNo),
  created_at: Timestamp,
  data: Schema.fromJsonString(Item),
  meta: JsonColumn(ItemMeta, {}),
})
const toEntry = (row: typeof ItemRow.Type): Entry => ({ pos: row.pos, item: row.data, meta: row.meta, write_no: row.write_no, created_at: row.created_at })
const ITEM = "pos, write_no, created_at, data, meta"

export const RequestRow = Schema.Struct({ write_no: Schema.NullOr(WriteNo), data: Schema.fromJsonString(ThreadRequest) })
const toStoredRequest = (row: typeof RequestRow.Type): StoredRequest => ({ request: row.data, write_no: row.write_no })
const TaskRequestRow = Schema.Struct({ ...RequestRow.fields, task_id: TaskId })

const itemRows = rowsOf(ItemRow)
const requestRows = rowsOf(RequestRow)
const taskRequestRows = rowsOf(TaskRequestRow)
const eventRows = rowsOf(Schema.Struct({ data: Schema.fromJsonString(Schema.Union([SavedEvent, UnknownEvent])) }))
const profileItemRows = rowsOf(Schema.Struct({ ...ItemRow.fields, task_id: TaskId }))
const posRows = rowsOf(Schema.Struct({ pos: Schema.Int, parent_id: NullableText }))
const readIds = idList(Schema.String)
const nRows = rowsOf(Schema.Struct({ n: Schema.NullOr(Schema.Finite) }))
const createdAtRows = rowsOf(Schema.Struct({ created_at: Timestamp }))
const seqRows = rowsOf(Schema.Struct({ seq: Schema.Int }))
const number = (statement: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>) => Effect.map(nRows(statement), (rows) => rows[0]?.n ?? null)
const exists = (statement: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>) => Effect.map(number(statement), (n) => n === 1)

export const keepFrom = (at: Timestamp): Timestamp => Timestamp.make(DateTime.formatIso(DateTime.subtract(DateTime.makeUnsafe(at), { days: KEEP_DAYS })))

export class ThreadStore extends Context.Service<ThreadStore>()("huntaway-server/threads/ThreadStore", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const nextWriteNo = Effect.map(
      number(sql`INSERT INTO counters (name, value) VALUES ('thread_write', 1) ON CONFLICT (name) DO UPDATE SET value = value + 1 RETURNING value AS n`),
      (n) => WriteNo.make(n ?? 1),
    )
    const seq = (task: TaskId) => Effect.map(number(sql`SELECT seq AS n FROM threads WHERE task_id = ${task}`), (n) => n ?? 0)
    const item = (task: TaskId, id: string) =>
      Effect.map(itemRows(sql`SELECT ${sql.literal(ITEM)} FROM thread_items WHERE task_id = ${task} AND id = ${id}`), (r) =>
        r[0] === undefined ? null : toEntry(r[0]),
      )
    const request = (task: TaskId, id: string) =>
      Effect.map(requestRows(sql`SELECT write_no, data FROM thread_requests WHERE task_id = ${task} AND id = ${id}`), (r) =>
        r[0] === undefined ? null : toStoredRequest(r[0]),
      )

    const putItem = Effect.fnUntraced(function* (task: TaskId, value: Item, at: Timestamp, writeNo: WriteNo | null) {
      yield* exec(sql`INSERT INTO thread_items (task_id, id, pos, type, parent_id, write_no, data, created_at, updated_at)
        VALUES (${task}, ${value.id}, (SELECT COALESCE(MAX(pos) + 1, 0) FROM thread_items WHERE task_id = ${task}), ${value.type},
                ${value.parent_id ?? null}, ${writeNo}, ${yield* toJson(value)}, ${value.created_at ?? at}, ${at})
        ON CONFLICT (task_id, id) DO UPDATE SET type = excluded.type, parent_id = excluded.parent_id, data = excluded.data, updated_at = excluded.updated_at`)
    })

    const putRequest = Effect.fnUntraced(function* (task: TaskId, value: ThreadRequest, at: Timestamp, writeNo: WriteNo | null) {
      yield* exec(sql`INSERT INTO thread_requests (task_id, id, pos, type, tool_call_id, write_no, open, data, created_at, updated_at)
        VALUES (${task}, ${value.id}, (SELECT COALESCE(MAX(pos) + 1, 0) FROM thread_requests WHERE task_id = ${task}), ${value.type},
                ${value.tool_call_id ?? null}, ${writeNo}, ${value.resolution === undefined ? 1 : 0}, ${yield* toJson(value)}, ${value.created_at ?? at}, ${at})
        ON CONFLICT (task_id, id) DO UPDATE SET type = excluded.type, tool_call_id = excluded.tool_call_id, open = excluded.open, data = excluded.data, updated_at = excluded.updated_at`)
    })

    const apply = Effect.fnUntraced(function* (task: TaskId, event: SavedEvent, at: Timestamp, writeNo: WriteNo | null) {
      switch (event.type) {
        case "item.added":
          yield* putItem(task, event.item, at, writeNo)
          break
        case "item.updated": {
          const found = yield* item(task, event.item_id)
          const next = found === null ? null : patched(found.item, event.patch)
          if (next !== null && next !== found?.item) yield* putItem(task, next, at, writeNo)
          break
        }
        case "request.opened":
          yield* putRequest(task, event.request, at, writeNo)
          break
        case "request.resolved": {
          const found = yield* request(task, event.request_id)
          if (found !== null) yield* putRequest(task, { ...found.request, resolution: event.resolution }, at, writeNo)
          break
        }
      }
    })

    const append = Effect.fnUntraced(function* (task: TaskId, events: ReadonlyArray<NewEvent>, options: AppendOptions) {
      const { at } = options
      const writeNo = options.writeNo ?? null
      if (events.length === 0 && (options.metas === undefined || options.metas.size === 0)) return []
      const n = events.length
      let last =
        (yield* number(
          sql`INSERT INTO threads (task_id, seq, created_at) VALUES (${task}, ${n}, ${at}) ON CONFLICT (task_id) DO UPDATE SET seq = seq + ${n} RETURNING seq - ${n} AS n`,
        )) ?? 0
      const saved: Array<SavedEvent> = []
      for (const e of events) {
        last += 1
        const event: SavedEvent = { ...e, thread_id: task, seq: last }
        yield* exec(
          sql`INSERT INTO thread_events (task_id, seq, type, data, created_at) VALUES (${task}, ${last}, ${event.type}, ${yield* toJson(event)}, ${at})`,
        )
        yield* apply(task, event, at, writeNo)
        saved.push(event)
      }
      for (const [id, meta] of options.metas ?? new Map())
        yield* exec(sql`UPDATE thread_items SET meta = ${yield* toJson(meta)} WHERE task_id = ${task} AND id = ${id}`)
      const from = keepFrom(at)
      const first = (yield* createdAtRows(sql`SELECT created_at FROM thread_events WHERE task_id = ${task} ORDER BY seq LIMIT 1`))[0]
      if (first !== undefined && first.created_at < from) yield* exec(sql`DELETE FROM thread_events WHERE task_id = ${task} AND created_at < ${from}`)
      return saved
    })

    const entries = (task: TaskId) =>
      Effect.map(itemRows(sql`SELECT ${sql.literal(ITEM)} FROM thread_items WHERE task_id = ${task} ORDER BY pos`), (r) => r.map(toEntry))
    const requests = (task: TaskId) =>
      Effect.map(requestRows(sql`SELECT write_no, data FROM thread_requests WHERE task_id = ${task} ORDER BY pos`), (r) => r.map((x) => x.data))
    const openRequests = (task: TaskId) =>
      Effect.map(requestRows(sql`SELECT write_no, data FROM thread_requests WHERE task_id = ${task} AND open = 1 ORDER BY pos`), (r) => r.map((x) => x.data))

    const count = (task: TaskId) => Effect.map(number(sql`SELECT COUNT(*) AS n FROM thread_items WHERE task_id = ${task}`), (n) => n ?? 0)
    const slice = (task: TaskId, start: number, n: number) =>
      Effect.map(itemRows(sql`SELECT ${sql.literal(ITEM)} FROM thread_items WHERE task_id = ${task} ORDER BY pos LIMIT ${n} OFFSET ${start}`), (r) =>
        r.map(toEntry),
      )
    const indexAt = (task: TaskId, pos: number) =>
      Effect.map(number(sql`SELECT COUNT(*) AS n FROM thread_items WHERE task_id = ${task} AND pos < ${pos}`), (n) => n ?? 0)
    const anchor = (task: TaskId, r: ThreadRequest) =>
      r.tool_call_id === undefined ? Effect.succeed(null) : number(sql`SELECT pos AS n FROM thread_items WHERE task_id = ${task} AND id = ${r.tool_call_id}`)

    const contextOf = Effect.fnUntraced(function* (task: TaskId, need: ReadonlySet<string>, from: number) {
      const out = new Set<number>()
      const seen = new Set<string>()
      for (const first of need) {
        let id: string | null = first
        while (id !== null && id !== "" && !seen.has(id)) {
          seen.add(id)
          const found: ReadonlyArray<{ readonly pos: number; readonly parent_id: string | null }> = yield* posRows(
            sql`SELECT pos, parent_id FROM thread_items WHERE task_id = ${task} AND id = ${id}`,
          )
          const row = found[0]
          if (row === undefined) break
          if (row.pos < from) out.add(row.pos)
          id = row.parent_id
        }
      }
      const positions = [...out].toSorted((a, b) => a - b)
      if (positions.length === 0) return []
      return (yield* itemRows(sql`SELECT ${sql.literal(ITEM)} FROM thread_items WHERE task_id = ${task} AND ${sql.in("pos", positions)} ORDER BY pos`)).map(
        toEntry,
      )
    })
    const indicesOf = (task: TaskId, context: ReadonlyArray<Entry>) => Effect.forEach(context, (e) => indexAt(task, e.pos), { concurrency: 1 })

    const window = Effect.fnUntraced(function* (task: TaskId, limit: number | undefined): Effect.fn.Return<ThreadState> {
      const n = yield* count(task)
      if (limit === undefined || n <= limit) return { items: (yield* entries(task)).map((e) => e.item), requests: yield* requests(task), seq: yield* seq(task) }
      const start = n - Math.max(0, Math.floor(limit))
      const rows = yield* slice(task, start, n - start)
      const from = rows[0]?.pos ?? Number.MAX_SAFE_INTEGER
      const all = yield* requests(task)
      const need = new Set<string>()
      for (const r of rows) if (r.item.parent_id !== undefined) need.add(r.item.parent_id)
      for (const r of all) {
        if (r.resolution !== undefined) continue
        if (r.parent_id !== undefined) need.add(r.parent_id)
        if (r.tool_call_id !== undefined) need.add(r.tool_call_id)
      }
      for (const id of yield* readIds(
        sql`SELECT id FROM thread_items WHERE task_id = ${task} AND +type = 'tool_call' AND pos < ${from} AND json_extract(data, '$.kind') = 'subagent' ORDER BY pos`,
      ))
        need.add(id)
      const context = yield* contextOf(task, need, from)
      const kept: Array<ThreadRequest> = []
      for (const r of all) {
        if (r.resolution === undefined) kept.push(r)
        else {
          const a = yield* anchor(task, r)
          if (a === null || a >= from) kept.push(r)
        }
      }
      const indices = yield* indicesOf(task, context)
      return {
        items: [...context, ...rows].map((e) => e.item),
        requests: kept,
        seq: yield* seq(task),
        ...(start > 0 ? { start } : {}),
        ...(start > 0 && indices.length > 0 ? { context: indices } : {}),
      }
    })

    const page = Effect.fnUntraced(function* (task: TaskId, before: number, limit: number): Effect.fn.Return<ItemPage> {
      const n = yield* count(task)
      const end = Math.max(0, Math.min(Math.floor(before), n))
      const start = Math.max(0, end - Math.max(0, Math.floor(limit)))
      const rows = start < end ? yield* slice(task, start, end - start) : []
      const need = new Set<string>()
      for (const r of rows) if (r.item.parent_id !== undefined) need.add(r.item.parent_id)
      const from = rows[0]?.pos ?? Number.MAX_SAFE_INTEGER
      const to = rows.at(-1)?.pos ?? -1
      const context = yield* contextOf(task, need, from)
      const anchored: Array<ThreadRequest> = []
      if (rows.length > 0) {
        for (const r of yield* requests(task)) {
          const a = yield* anchor(task, r)
          if (a !== null && a >= from && a <= to) anchored.push(r)
        }
      }
      return {
        thread_id: task,
        items: [...context, ...rows].map((e) => e.item),
        requests: anchored,
        start,
        context: yield* indicesOf(task, context),
        seq: yield* seq(task),
      }
    })

    const eventsAfter = Effect.fnUntraced(function* (task: TaskId, after: number): Effect.fn.Return<ReadonlyArray<StoredEvent> | null> {
      const last = yield* seq(task)
      if (after >= last) return []
      const first = (yield* number(sql`SELECT MIN(seq) AS n FROM thread_events WHERE task_id = ${task}`)) ?? last + 1
      if (after < first - 1) return null
      return (yield* eventRows(sql`SELECT data FROM thread_events WHERE task_id = ${task} AND seq > ${after} ORDER BY seq`)).map((r): StoredEvent => r.data)
    })

    return {
      nextWriteNo,
      append,
      seq,
      item,
      request,
      entries,
      requests,
      openRequests,
      window,
      page,
      eventsAfter,
      prune: (before: Timestamp) => Effect.map(seqRows(sql`DELETE FROM thread_events WHERE created_at < ${before} RETURNING seq`), (r) => r.length),
      newest: (task: TaskId, scan: Scan) =>
        Effect.map(
          itemRows(
            sql`SELECT ${sql.literal(ITEM)} FROM thread_items WHERE task_id = ${task} AND ${sql.and([
              sql`+type IN ${sql.in(scan.types)}`,
              ...(scan.upto === undefined ? [] : [sql`pos <= ${scan.upto}`]),
              ...(scan.before === undefined ? [] : [sql`pos < ${scan.before}`]),
              ...(scan.after === undefined ? [] : [sql`created_at > ${scan.after}`]),
              ...(scan.id === undefined ? [] : [sql`(id = ${scan.id} OR json_extract(meta, '$.call_id') = ${scan.id})`]),
              ...(scan.subagentTask === undefined ? [] : [sql`json_extract(meta, '$.subagent_task') = ${scan.subagentTask}`]),
            ])} ORDER BY pos DESC LIMIT ${scan.limit}`,
          ),
          (r) => r.map(toEntry),
        ),
      toolCallsSince: (task: TaskId, after: Timestamp | null) =>
        Effect.map(
          itemRows(
            sql`SELECT ${sql.literal(ITEM)} FROM thread_items WHERE task_id = ${task} AND +type = 'tool_call' AND created_at > ${after ?? ""} ORDER BY pos`,
          ),
          (r) => r.map(toEntry),
        ),
      userMessagedSince: (task: TaskId, at: Timestamp) =>
        exists(sql`SELECT EXISTS(SELECT 1 FROM thread_items WHERE task_id = ${task} AND +type = 'user_message' AND created_at >= ${at}) AS n`),
      userMessageAfter: (task: TaskId, n: WriteNo) =>
        exists(sql`SELECT EXISTS(SELECT 1 FROM thread_items WHERE task_id = ${task} AND +type = 'user_message' AND write_no > ${n}) AS n`),
      firstUserMessage: (task: TaskId) =>
        Effect.map(number(sql`SELECT MIN(write_no) AS n FROM thread_items WHERE task_id = ${task} AND +type = 'user_message'`), (n) =>
          n === null ? null : WriteNo.make(n),
        ),
      userMessagesBetween: (profile: ProfileId, from: Timestamp, to: Timestamp) =>
        Effect.map(
          profileItemRows(sql`SELECT i.task_id, i.pos, i.write_no, i.created_at, i.data, i.meta FROM thread_items i JOIN tasks t ON t.id = i.task_id
              WHERE i.type = 'user_message' AND i.created_at >= ${from} AND i.created_at < ${to} AND t.profile_id = ${profile} ORDER BY i.created_at, i.task_id, i.pos`),
          (r) => r.map((x): ProfileUserMessage => ({ task_id: x.task_id, entry: toEntry(x) })),
        ),
      openQuestions: (task: TaskId) =>
        Effect.map(requestRows(sql`SELECT write_no, data FROM thread_requests WHERE task_id = ${task} AND +type = 'question' AND open = 1 ORDER BY pos`), (r) =>
          r.map(toStoredRequest),
        ),
      openConnections: Effect.map(
        taskRequestRows(sql`SELECT r.task_id, r.write_no, r.data FROM tasks t JOIN thread_requests r ON r.task_id = t.id
          WHERE t.task_type IN ('assistant', 'routine') AND r.type = 'question' AND r.open = 1 AND json_extract(r.data, '$.metadata.connection') IS NOT NULL ORDER BY r.task_id, r.pos`),
        (r) => r.map((x) => ({ task_id: x.task_id, stored: toStoredRequest(x) })),
      ),
      askedIn: (task: TaskId, callId: string) =>
        exists(
          sql`SELECT EXISTS(SELECT 1 FROM thread_requests WHERE task_id = ${task} AND +type = 'question' AND json_extract(data, '$.metadata.call_id') = ${callId}) AS n`,
        ),
      unreadReports: (task: TaskId) =>
        Effect.map(
          itemRows(sql`SELECT ${sql.literal(ITEM)} FROM thread_items WHERE task_id = ${task} AND +type = 'notice'
              AND json_extract(data, '$.code') = 'routine_report' AND json_extract(data, '$.metadata.read') IS NOT 1 ORDER BY pos`),
          (r) => r.map(toEntry),
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
