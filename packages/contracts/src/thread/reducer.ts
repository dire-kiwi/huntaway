import { Schema } from "effect"
import { type Delta, type SavedEvent, ThreadEvent, type UnknownEvent } from "./Event.ts"
import type { Item } from "./Item.ts"
import type { ThreadRequest } from "./Request.ts"
import { type Preview, type Snapshot, type ThreadMessage, ThreadPreview, ThreadSnapshot } from "./Snapshot.ts"
import type { Thread } from "./Thread.ts"

export type AnyThreadEvent = ThreadEvent | UnknownEvent

const isKnown = Schema.is(ThreadEvent)
const isPreview = Schema.is(ThreadPreview)
const isSnapshot = Schema.is(ThreadSnapshot)

export const initialState = (thread: Thread): Snapshot => ({ thread, items: [], requests: [], seq: 0 })

export const applyEvent = (state: Snapshot, event: AnyThreadEvent): Snapshot => {
  if (event.thread_id !== state.thread.id) return state
  if (!isKnown(event)) return event.seq <= state.seq ? state : { ...state, seq: event.seq }
  if (event.type === "delta") return applyDelta(state, event)
  if (event.seq <= state.seq) return state
  return { ...applySaved(state, event), seq: event.seq }
}

export const applyEvents = (state: Snapshot, events: Iterable<AnyThreadEvent>): Snapshot => {
  let next = state
  for (const event of events) next = applyEvent(next, event)
  return next
}

export const openRequests = (state: Pick<Snapshot, "requests">): ReadonlyArray<ThreadRequest> => state.requests.filter((r) => r.resolution === undefined)

export const isGap = (state: Snapshot, event: AnyThreadEvent): boolean =>
  event.type !== "delta" && event.thread_id === state.thread.id && event.seq > state.seq + 1

export const patched = <T extends Item>(item: T, patch: Readonly<Record<string, unknown>>): T => {
  const changes = Object.entries(patch).filter(([k, v]) => k !== "id" && k !== "type" && (v === null ? k in item : Reflect.get(item, k) !== v))
  if (changes.length === 0) return item
  const next = { ...item }
  for (const [k, v] of changes) {
    if (v === null) Reflect.deleteProperty(next, k)
    else Reflect.set(next, k, v)
  }
  return next
}

export const previewAfter = (preview: Preview | null, message: ThreadMessage): Preview | null => {
  if (message.type === "snapshot" && isSnapshot(message)) return message.preview
  if (message.type === "preview" && isPreview(message)) {
    if (message.text === "") return preview
    const current = preview !== null && preview.item_id === message.item_id ? preview : { item_id: message.item_id, text: "" }
    const have = current.text.length - message.offset
    if (have >= message.text.length) return current
    return { item_id: current.item_id, text: current.text + (have > 0 ? message.text.slice(have) : message.text) }
  }
  if (isKnown(message) && message.type === "item.added" && message.item.parent_id === undefined) return null
  return preview
}

const applyDelta = (state: Snapshot, event: Delta): Snapshot => {
  if (event.seq < state.seq || event.text === "") return state
  return withItem(state, event.item_id, (item) => {
    if (item.type !== "assistant_message" && item.type !== "reasoning") return item
    if ((item.type === "assistant_message") !== (event.kind === "text")) return item
    const have = item.text.length - event.offset
    if (have < 0 || have >= event.text.length) return item
    return { ...item, text: item.text + event.text.slice(have) }
  })
}

const applySaved = (state: Snapshot, event: SavedEvent): Snapshot => {
  if (event.type === "item.added") {
    const at = indexOf(state.items, event.item.id)
    return { ...state, items: at < 0 ? [...state.items, event.item] : state.items.with(at, event.item) }
  }
  if (event.type === "item.updated") return withItem(state, event.item_id, (item) => patched(item, event.patch))
  if (event.type === "request.opened") {
    const at = indexOf(state.requests, event.request.id)
    return { ...state, requests: at < 0 ? [...state.requests, event.request] : state.requests.with(at, event.request) }
  }
  const at = indexOf(state.requests, event.request_id)
  const request = state.requests[at]
  return request === undefined ? state : { ...state, requests: state.requests.with(at, { ...request, resolution: event.resolution }) }
}

const withItem = (state: Snapshot, id: string, change: (item: Item) => Item): Snapshot => {
  const at = indexOf(state.items, id)
  const item = state.items[at]
  if (item === undefined) return state
  const next = change(item)
  return next === item ? state : { ...state, items: state.items.with(at, next) }
}

const indexOf = (list: ReadonlyArray<{ readonly id: string }>, id: string): number => list.findLastIndex((x) => x.id === id)
