import type { Item } from "./Item.ts"
import type { ThreadRequest } from "./Request.ts"
import type { ItemPage, Snapshot } from "./Snapshot.ts"

export const snapshotWindow = (state: Snapshot, limit?: number): Snapshot => {
  const items = state.items
  if (limit === undefined || items.length <= limit) return state
  const start = items.length - Math.max(0, Math.floor(limit))
  const at = indices(items)
  const need = new Set<string>()
  for (const item of items.slice(start)) need.add(item.parent_id ?? "")
  for (const r of state.requests) {
    if (r.resolution !== undefined) continue
    need.add(r.parent_id ?? "")
    need.add(r.tool_call_id ?? "")
  }
  for (const item of items.slice(0, start)) if (isSubagent(item)) need.add(item.id)
  const context = contextOf(items, at, need, start)
  return windowOf(
    state,
    [...pick((i) => items[i], context), ...items.slice(start)],
    state.requests.filter((r) => {
      if (r.resolution === undefined) return true
      const a = anchor(at, r)
      return a < 0 || a >= start
    }),
    start,
    context,
  )
}

export const itemPage = (state: Snapshot, before: number, limit: number): ItemPage => {
  const items = state.items
  const end = Math.max(0, Math.min(Math.floor(before), items.length))
  const start = Math.max(0, end - Math.max(0, Math.floor(limit)))
  const at = indices(items)
  const need = new Set<string>()
  for (const item of items.slice(start, end)) need.add(item.parent_id ?? "")
  const context = contextOf(items, at, need, start)
  return {
    thread_id: state.thread.id,
    items: [...pick((i) => items[i], context), ...items.slice(start, end)],
    requests: state.requests.filter((r) => {
      const a = anchor(at, r)
      return a >= start && a < end
    }),
    start,
    context,
    seq: state.seq,
  }
}

export const withPage = (state: Snapshot, page: ItemPage): Snapshot => {
  const before = state.start ?? 0
  const own = state.context ?? []
  const theirs = page.context
  const body = page.items.slice(theirs.length)
  if (page.thread_id !== state.thread.id || before === 0 || page.start + body.length !== before || page.start >= before) return state
  const fresh = new Set(body.map((i) => i.id))
  const ctx = new Map<number, Item>()
  const keep = (list: ReadonlyArray<Item>) => (index: number, i: number) => {
    const item = list[i]
    if (item !== undefined && index < page.start && !fresh.has(item.id)) ctx.set(index, item)
  }
  own.forEach(keep(state.items))
  theirs.forEach(keep(page.items))
  const context = [...ctx.keys()].toSorted((a, b) => a - b)
  const kept = state.items.slice(own.length).filter((i) => !fresh.has(i.id))
  const pageRequests = new Map(page.requests.map((r) => [r.id, r]))
  const requests = [...page.requests.filter((r) => !state.requests.some((s) => s.id === r.id)), ...state.requests.map((r) => pageRequests.get(r.id) ?? r)]
  return windowOf(state, [...pick((i) => ctx.get(i), context), ...body, ...kept], requests, page.start, context)
}

export const requestAnchor = (items: ReadonlyArray<Item>, request: ThreadRequest): number => anchor(indices(items), request)
export const isSubagent = (item: Item): boolean => item.type === "tool_call" && item.kind === "subagent"

export const isRunningSubagent = (item: Item): boolean =>
  item.type === "tool_call" &&
  item.kind === "subagent" &&
  (item.subagent === undefined ? item.status === "pending" || item.status === "running" : item.subagent.status === "running")

const windowOf = (
  state: Snapshot,
  items: ReadonlyArray<Item>,
  requests: ReadonlyArray<ThreadRequest>,
  start: number,
  context: ReadonlyArray<number>,
): Snapshot => ({
  thread: state.thread,
  items,
  requests,
  seq: state.seq,
  ...(start > 0 ? { start } : {}),
  ...(start > 0 && context.length > 0 ? { context } : {}),
})

const anchor = (at: ReadonlyMap<string, number>, r: ThreadRequest): number => (r.tool_call_id === undefined ? undefined : at.get(r.tool_call_id)) ?? -1
const indices = (items: ReadonlyArray<Item>): ReadonlyMap<string, number> => new Map(items.map((item, i) => [item.id, i]))

const pick = (get: (index: number) => Item | undefined, positions: ReadonlyArray<number>): ReadonlyArray<Item> =>
  positions.flatMap((i) => {
    const item = get(i)
    return item === undefined ? [] : [item]
  })

const contextOf = (items: ReadonlyArray<Item>, at: ReadonlyMap<string, number>, need: ReadonlySet<string>, start: number): ReadonlyArray<number> => {
  const out = new Set<number>()
  const seen = new Set<string>()
  for (const first of need) {
    for (let id: string | undefined = first; id !== undefined && id !== "" && !seen.has(id);) {
      seen.add(id)
      const i = at.get(id)
      if (i === undefined) break
      if (i < start) out.add(i)
      id = items[i]?.parent_id
    }
  }
  return [...out].toSorted((a, b) => a - b)
}
