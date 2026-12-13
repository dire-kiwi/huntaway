import { NOTIFY_EVENTS, readyToCheck, type HostTask, type NotifyEvent } from "@huntaway/client"
import type { Status } from "@huntaway/contracts"
import { DateTime, Option, Schema } from "effect"

export type NotifyMode = "off" | "notify" | "sound" | "both"

export const NOTIFY_MODES: ReadonlyArray<{ readonly id: NotifyMode; readonly label: string }> = [
  { id: "off", label: "Off" },
  { id: "notify", label: "Notifications" },
  { id: "sound", label: "Sound" },
  { id: "both", label: "Both" },
]

export const showsNotifications = (m: NotifyMode): boolean => m === "notify" || m === "both"
export const playsSound = (m: NotifyMode): boolean => m === "sound" || m === "both"

export interface NotifySettings {
  readonly mode: NotifyMode
  readonly events: Readonly<Record<NotifyEvent, boolean>>
  readonly count: boolean
}

export const DEFAULT_NOTIFY: NotifySettings = { mode: "off", events: { attention: true, review: true, merge: false, done: false }, count: true }

const KEY = "ia.notifications"
const Stored = Schema.Struct({ mode: Schema.optional(Schema.Unknown), events: Schema.optional(Schema.Unknown), count: Schema.optional(Schema.Unknown) })
const decodeStored = Schema.decodeUnknownOption(Schema.fromJsonString(Stored))
const isMode = Schema.is(Schema.Literals(["off", "notify", "sound", "both"]))
const isEvents = Schema.is(Schema.Record(Schema.String, Schema.Unknown))
const encodeSettings = Schema.encodeUnknownOption(
  Schema.fromJsonString(
    Schema.Struct({
      mode: Schema.String,
      events: Schema.Struct({ attention: Schema.Boolean, review: Schema.Boolean, merge: Schema.Boolean, done: Schema.Boolean }),
      count: Schema.Boolean,
    }),
  ),
)

const unsaved: { raw: string | null } = { raw: null }

function readSaved(): string | null {
  try {
    return window.localStorage.getItem(KEY)
  } catch {
    return unsaved.raw
  }
}

function parseSettings(raw: string | null): NotifySettings {
  const saved = Option.getOrUndefined(decodeStored(raw ?? "{}"))
  if (saved === undefined) return DEFAULT_NOTIFY
  const events = isEvents(saved.events) ? saved.events : {}
  const flag = (e: NotifyEvent) => (typeof events[e] === "boolean" ? events[e] : DEFAULT_NOTIFY.events[e])
  return {
    mode: isMode(saved.mode) ? saved.mode : DEFAULT_NOTIFY.mode,
    events: { attention: flag("attention"), review: flag("review"), merge: flag("merge"), done: flag("done") },
    count: typeof saved.count === "boolean" ? saved.count : DEFAULT_NOTIFY.count,
  }
}

const cache: { current: { readonly raw: string | null; readonly settings: NotifySettings } | null } = { current: null }

export function notifySettings(): NotifySettings {
  const raw = readSaved()
  if (cache.current?.raw !== raw) cache.current = { raw, settings: parseSettings(raw) }
  return cache.current.settings
}

const listeners = new Set<() => void>()

export function saveNotifySettings(s: NotifySettings): void {
  const raw = Option.getOrNull(encodeSettings(s))
  if (raw === null) return
  try {
    window.localStorage.setItem(KEY, raw)
  } catch {
    unsaved.raw = raw
  }
  for (const l of listeners) l()
}

export function onNotifySettings(cb: () => void): () => void {
  const storage = (e: StorageEvent) => {
    if (e.key === KEY) cb()
  }
  listeners.add(cb)
  window.addEventListener("storage", storage)
  return () => {
    listeners.delete(cb)
    window.removeEventListener("storage", storage)
  }
}

const STOPPED = "Stopped by user"
type Seen = Pick<HostTask, "kind" | "status" | "running" | "review" | "attention_reason">

export function taskEvent(prev: Seen, next: Seen): NotifyEvent | null {
  if (next.kind !== "task") return null
  if (next.status === "needs_attention" && prev.status !== "needs_attention") return next.attention_reason === STOPPED ? null : "attention"
  if (readyToCheck(next) && !readyToCheck(prev)) return "review"
  if (next.status === "ready_for_merge" && prev.status !== "ready_for_merge") return "merge"
  if (next.status === "done" && prev.status !== "done") return "done"
  return null
}

export const EVENT_STATUS: Readonly<Record<NotifyEvent, Status>> = { attention: "needs_attention", review: "in_review", merge: "ready_for_merge", done: "done" }
export const stillApplies = (e: NotifyEvent, t: Seen): boolean => (e === "review" ? readyToCheck(t) : t.status === EVENT_STATUS[e])
const RESOLUTIONS: Readonly<Record<string, string>> = { done: "Done", not_done: "Closed: not done", wont_fix: "Closed: won't fix" }

export function notificationText(
  e: NotifyEvent,
  t: Pick<HostTask, "key" | "title" | "attention_reason" | "review" | "resolution">,
): { readonly title: string; readonly body: string } {
  const body =
    e === "attention"
      ? t.attention_reason
        ? `Needs attention: ${t.attention_reason}`
        : "Needs attention"
      : e === "review"
        ? t.review?.state === "passed"
          ? "Ready to review: its review passed"
          : "Ready to review"
        : e === "merge"
          ? "Ready for merge"
          : (RESOLUTIONS[t.resolution ?? "done"] ?? "Done")
  return { title: `${t.key} ${t.title}`, body: body.length > 200 ? `${body.slice(0, 199)}…` : body }
}

export function attentionCount(tasks: Iterable<Pick<HostTask, "kind" | "status">>): number {
  let n = 0
  for (const t of tasks) if (t.kind === "task" && t.status === "needs_attention") n++
  return n
}

export const REVIEW_GRACE_MS = 5_000
export { NOTIFY_EVENTS }

const MOVES_KEY = "ia.movedHere"
const MOVE_MS = 15_000
const Moves = Schema.Record(Schema.String, Schema.Struct({ status: Schema.String, at: Schema.Finite }))
type Moves = typeof Moves.Type
const decodeMoves = Schema.decodeUnknownOption(Schema.fromJsonString(Moves))
const encodeMoves = Schema.encodeUnknownOption(Schema.fromJsonString(Moves))
const now = () => DateTime.toEpochMillis(DateTime.nowUnsafe())

function readMoves(): Moves {
  try {
    return Option.getOrElse(decodeMoves(window.localStorage.getItem(MOVES_KEY) ?? "{}"), () => ({}))
  } catch {
    return {}
  }
}

export function noteMove(host: string, id: string, status: Status): void {
  const t = now()
  const moves = Object.fromEntries(Object.entries(readMoves()).filter(([, m]) => t - m.at < MOVE_MS))
  moves[`${host}:${id}`] = { status, at: t }
  const raw = Option.getOrNull(encodeMoves(moves))
  try {
    if (raw !== null) window.localStorage.setItem(MOVES_KEY, raw)
  } catch {
    // ignore storage errors
  }
}

export function movedHere(host: string, id: string, status: Status): boolean {
  const m = readMoves()[`${host}:${id}`]
  return m !== undefined && m.status === status && now() - m.at < MOVE_MS
}
