import { Option, Schema } from "effect"
import { boardAtom, onLiveTaskChange, readyToCheck, type HostTask, type NotifyEvent } from "@huntaway/client"
import { parse } from "../../router"
import { isOpenBoard } from "../../state/auth"
import { board } from "../../state/board"
import { nowMillis } from "../../state/clock"
import {
  attentionCount,
  EVENT_STATUS,
  movedHere,
  notificationText,
  notifySettings,
  onNotifySettings,
  playsSound,
  REVIEW_GRACE_MS,
  showsNotifications,
  stillApplies,
  taskEvent,
} from "../../state/notify"
import { registry } from "../../state/registry"
import { onNavigate, openTask } from "../../state/route"
import { after, every } from "../../state/timers"

interface Desktop {
  readonly setBadgeCount?: (n: number) => void
  readonly focus?: () => void
}
const desktop = (): Desktop | null => {
  const bridge: unknown = Reflect.get(window, "huntawayDesktop")
  if (typeof bridge !== "object" || bridge === null) return null
  const call =
    (name: string) =>
    (...args: ReadonlyArray<unknown>) => {
      const f: unknown = Reflect.get(bridge, name)
      if (typeof f === "function") Reflect.apply(f, bridge, args)
    }
  return { setBadgeCount: call("setBadgeCount"), focus: call("focus") }
}
export const inDesktopApp = (): boolean => desktop() !== null

export type NotifyPermission = NotificationPermission | "insecure" | "unsupported" | "preview"
export function notifyPermission(): NotifyPermission {
  if (isOpenBoard()) return "preview"
  if (!window.isSecureContext) return "insecure"
  if (typeof Notification === "undefined") return "unsupported"
  return Notification.permission
}

const tab = Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, "0")).join("")
const Leader = Schema.Struct({ tab: Schema.String, at: Schema.Finite })
const Focus = Schema.Struct({ tab: Schema.String, task: Schema.NullOr(Schema.String) })

function read<S extends Schema.Codec<unknown, unknown>>(key: string, schema: S): S["Type"] | null {
  try {
    const raw = window.localStorage.getItem(key)
    return raw === null ? null : Option.getOrNull(Schema.decodeOption(Schema.fromJsonString(schema))(raw))
  } catch {
    return null
  }
}
function write<S extends Schema.Codec<unknown, unknown>>(key: string, schema: S, value: S["Type"]): void {
  const raw = Option.getOrNull(Schema.encodeUnknownOption(Schema.fromJsonString(schema))(value))
  if (typeof raw === "string") window.localStorage.setItem(key, raw)
}

const leader: { leading: () => boolean } = { leading: () => false }
function lead(): void {
  const locks: unknown = Reflect.get(navigator, "locks")
  if (locks !== undefined && locks !== null) {
    const held = { now: false }
    leader.leading = () => held.now
    const forever = Promise.withResolvers<void>().promise
    navigator.locks
      .request("ia.notifications", () => {
        held.now = true
        return forever
      })
      .catch(() => {})
    return
  }
  const KEY = "ia.notifyLeader"
  const beat = () => {
    try {
      const cur = read(KEY, Leader)
      const now = nowMillis()
      if (!cur || cur.tab === tab || now - cur.at > 6_000) write(KEY, Leader, { tab, at: now })
      return read(KEY, Leader)?.tab === tab
    } catch {
      return true
    }
  }
  leader.leading = beat
  beat()
  every("2 seconds", beat)
  window.addEventListener("pagehide", () => {
    try {
      if (read(KEY, Leader)?.tab === tab) window.localStorage.removeItem(KEY)
    } catch {
      // ignore
    }
  })
}

function openTaskId(): string | null {
  const route = parse(window.location.pathname)
  return new URLSearchParams(window.location.search).get("task") ?? (route.name === "task" ? route.taskId : null)
}
const focused = () => document.visibilityState === "visible" && document.hasFocus()
const FOCUS_KEY = "ia.focusedTask"

function shareFocus(): void {
  try {
    const cur = read(FOCUS_KEY, Focus)
    if (focused()) {
      const task = openTaskId()
      if (cur?.tab !== tab || cur.task !== task) write(FOCUS_KEY, Focus, { tab, task })
    } else if (cur?.tab === tab) window.localStorage.removeItem(FOCUS_KEY)
  } catch {
    // ignore
  }
}
const openInFocus = (id: string): boolean => (focused() ? openTaskId() === id : read(FOCUS_KEY, Focus)?.task === id)

const shown = new Map<string, { readonly n: Notification; readonly event: NotifyEvent }>()
const keyOf = (t: { readonly host_id: string; readonly id: string }) => `${t.host_id}:${t.id}`
function close(key: string): void {
  shown.get(key)?.n.close()
  shown.delete(key)
}
function closeOpened(id: unknown): void {
  if (typeof id === "string" && id) for (const key of shown.keys()) if (key.endsWith(`:${id}`)) close(key)
}

export function showNotification(title: string, body: string, t?: HostTask): Notification | undefined {
  if (notifyPermission() !== "granted") return undefined
  try {
    const n = new Notification(title, { body, icon: "/icon.svg", silent: true })
    n.addEventListener("click", () => {
      n.close()
      window.focus()
      desktop()?.focus?.()
      if (t) openTask(t.id)
    })
    return n
  } catch {
    return undefined
  }
}

function present(t: HostTask, event: NotifyEvent): void {
  const settings = notifySettings()
  if (settings.mode === "off" || !settings.events[event] || !leader.leading()) return
  if (openInFocus(t.id) || movedHere(t.host_id, t.id, EVENT_STATUS[event])) return
  if (playsSound(settings.mode)) chime(event)
  if (!showsNotifications(settings.mode)) return
  const { title, body } = notificationText(event, t)
  const key = keyOf(t)
  close(key)
  const n = showNotification(title, body, t)
  if (!n) return
  shown.set(key, { n, event })
  n.addEventListener("close", () => {
    if (shown.get(key)?.n === n) shown.delete(key)
  })
}

const pending = new Map<string, () => void>()
function cancel(key: string): void {
  pending.get(key)?.()
  pending.delete(key)
}

function observe(prev: HostTask, next: HostTask): void {
  const key = keyOf(next)
  if (!readyToCheck(next)) cancel(key)
  const e = taskEvent(prev, next)
  if (!e) return
  if (e !== "review") return present(next, e)
  if (pending.has(key)) return
  pending.set(
    key,
    after(REVIEW_GRACE_MS, () => {
      pending.delete(key)
      const cur = board.get().tasks[next.id]
      if (cur?.host_id === next.host_id && readyToCheck(cur)) present(cur, "review")
    }),
  )
}

function taskChanged(prev: HostTask | undefined, next: HostTask): void {
  const s = shown.get(keyOf(next))
  if (s && !stillApplies(s.event, next)) close(keyOf(next))
  if (prev) observe(prev, next)
}

const sound: { audio: AudioContext | null; chimed: number } = { audio: null, chimed: 0 }
export function unlockSound(): void {
  if (!playsSound(notifySettings().mode) || typeof AudioContext === "undefined") return
  sound.audio ??= new AudioContext()
  if (sound.audio.state !== "running") sound.audio.resume().catch(() => {})
}

export function chime(event: NotifyEvent): void {
  unlockSound()
  const audio = sound.audio
  const now = nowMillis()
  if (!audio || audio.state === "closed" || now - sound.chimed < 1_000) return
  sound.chimed = now
  ;(event === "attention" ? [880, 660] : [660, 880]).forEach((f, i) => {
    const at = audio.currentTime + 0.02 + i * 0.16
    const osc = audio.createOscillator()
    const gain = audio.createGain()
    osc.type = "sine"
    osc.frequency.value = f
    gain.gain.setValueAtTime(0.0001, at)
    gain.gain.exponentialRampToValueAtTime(0.25, at + 0.015)
    gain.gain.exponentialRampToValueAtTime(0.0001, at + 0.45)
    osc.connect(gain).connect(audio.destination)
    osc.start(at)
    osc.stop(at + 0.5)
  })
}

const icon: {
  current: { readonly link: HTMLLinkElement; readonly href: string; readonly type: string; readonly image: Promise<HTMLImageElement | null> } | null
} = { current: null }
const count = { drawn: -1, title: "Huntaway" }

function drawBadge(link: HTMLLinkElement, image: HTMLImageElement | null, n: number): void {
  const canvas = document.createElement("canvas")
  canvas.width = canvas.height = 64
  const ctx = canvas.getContext("2d")
  if (!ctx) return
  if (image) ctx.drawImage(image, 0, 0, 64, 64)
  const label = n > 99 ? "99+" : String(n)
  ctx.beginPath()
  ctx.arc(42, 42, 22, 0, Math.PI * 2)
  ctx.fillStyle = "#f59e0b"
  ctx.fill()
  ctx.lineWidth = 4
  ctx.strokeStyle = "#0b0b0e"
  ctx.stroke()
  ctx.fillStyle = "#0b0b0e"
  ctx.font = `bold ${label.length > 2 ? 18 : label.length > 1 ? 24 : 30}px system-ui, sans-serif`
  ctx.textAlign = "center"
  ctx.textBaseline = "middle"
  ctx.fillText(label, 42, 44)
  link.type = "image/png"
  link.href = canvas.toDataURL("image/png")
}

function setIcon(n: number): void {
  const link = icon.current?.link ?? document.querySelector<HTMLLinkElement>('link[rel="icon"]')
  if (!link) return
  if (!icon.current) {
    const image = new Image()
    const loaded = Promise.withResolvers<HTMLImageElement | null>()
    image.addEventListener("load", () => loaded.resolve(image))
    image.addEventListener("error", () => loaded.resolve(null))
    image.src = link.href
    icon.current = { link, href: link.href, type: link.type, image: loaded.promise }
  }
  if (!n) {
    link.type = icon.current.type
    link.href = icon.current.href
    return
  }
  void icon.current.image.then((image) => {
    if (count.drawn === n) drawBadge(link, image, n)
  })
}

const showTitle = () => {
  document.title = count.drawn > 0 ? `(${count.drawn}) ${count.title}` : count.title
}

export function setTitleProfile(profile: string | undefined): void {
  count.title = profile ? `${profile} · Huntaway` : "Huntaway"
  showTitle()
}

function showCount(): void {
  const n = notifySettings().count ? attentionCount(Object.values(board.get().tasks)) : 0
  if (n === count.drawn) return
  count.drawn = n
  showTitle()
  setIcon(n)
  desktop()?.setBadgeCount?.(n)
}

const started = { yes: false }
export function startNotifications(): void {
  if (started.yes) return
  started.yes = true
  lead()
  onLiveTaskChange(taskChanged)
  registry.subscribe(boardAtom, showCount)
  onNotifySettings(showCount)
  showCount()
  for (const e of ["pointerdown", "keydown"]) document.addEventListener(e, unlockSound, { capture: true, passive: true })
  const focusChanged = () => {
    shareFocus()
    if (focused()) closeOpened(openTaskId())
  }
  window.addEventListener("focus", focusChanged)
  window.addEventListener("blur", focusChanged)
  document.addEventListener("visibilitychange", focusChanged)
  onNavigate(focusChanged)
  window.addEventListener("pagehide", () => {
    try {
      if (read(FOCUS_KEY, Focus)?.tab === tab) window.localStorage.removeItem(FOCUS_KEY)
    } catch {
      // ignore
    }
  })
  window.addEventListener("storage", (e) => {
    if (e.key === FOCUS_KEY) closeOpened(read(FOCUS_KEY, Focus)?.task)
  })
  shareFocus()
}
