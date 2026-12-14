import { Effect, Option, Schema } from "effect"
import { Atom, type AtomRegistry } from "effect/reactivity"
import { callHub, type CallError, hubHealthAtom, type Methods, mutate } from "@huntaway/client"
import type { PushDevice, PushEventsPatch } from "@huntaway/contracts"
import { errorText, runExit } from "../../state/mutation"
import { notifySettings } from "../../state/notify"
import { navigate, openTask } from "../../state/route"
import { inDesktopApp } from "./notifier"

export type PushSupport = "ok" | "insecure" | "install" | "desktop" | "unsupported"
const IOS = /iPhone|iPad|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)
const installed = () => window.matchMedia("(display-mode: standalone)").matches || Reflect.get(navigator, "standalone") === true

export function pushSupport(): PushSupport {
  if (inDesktopApp()) return "desktop"
  if (!window.isSecureContext) return "insecure"
  if (!("serviceWorker" in navigator) || !("PushManager" in window) || typeof Notification === "undefined")
    return IOS && !installed() ? "install" : "unsupported"
  return "ok"
}

export function deviceName(): string {
  const ua = navigator.userAgent
  const browser =
    (
      [
        [/Edg\//, "Edge"],
        [/Firefox\//, "Firefox"],
        [/SamsungBrowser\//, "Samsung Internet"],
        [/Chrome\/|CriOS\//, "Chrome"],
        [/Safari\//, "Safari"],
      ] as const
    ).find(([re]) => re.test(ua))?.[1] ?? "Browser"
  const os = /iPhone/.test(ua)
    ? "iPhone"
    : /iPad/.test(ua) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)
      ? "iPad"
      : ((
          [
            [/Android/, "Android"],
            [/Mac OS X|Macintosh/, "macOS"],
            [/Windows/, "Windows"],
            [/Linux/, "Linux"],
          ] as const
        ).find(([re]) => re.test(ua))?.[1] ?? "")
  return `${installed() ? "Huntaway" : browser}${os ? ` on ${os}` : ""}`
}

export class PushFailed extends Schema.TaggedError<PushFailed, { readonly brand: unique symbol }>()("PushFailed", { message: Schema.String }) {}
const browser = <A>(f: () => Promise<A>): Effect.Effect<A, PushFailed> => Effect.tryPromise({ try: f, catch: (e) => new PushFailed({ message: errorText(e) }) })
export const onHub = <M extends keyof Methods>(method: M, payload: Methods[M]["payload"]) =>
  Atom.getResult(hubHealthAtom).pipe(Effect.flatMap((health) => mutate(method, health.host_id, payload)))

const registration: Effect.Effect<ServiceWorkerRegistration | null> = Effect.suspend(() =>
  "serviceWorker" in navigator
    ? Effect.promise(() => navigator.serviceWorker.ready).pipe(Effect.timeoutOption("5 seconds"), Effect.map(Option.getOrNull))
    : Effect.succeed(null),
)
export const currentSubscription: Effect.Effect<PushSubscription | null, PushFailed> = Effect.flatMap(registration, (reg) =>
  reg ? browser(() => reg.pushManager.getSubscription()) : Effect.succeed(null),
)
export const endpointAtom = Atom.make(Effect.map(currentSubscription, (sub) => sub?.endpoint ?? null))

const fromB64 = (s: string) => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0))
function sameKey(sub: PushSubscription, publicKey: string): boolean {
  const key = sub.options.applicationServerKey
  if (!key) return false
  const a = new Uint8Array(key)
  const b = fromB64(publicKey)
  return a.length === b.length && a.every((x, i) => x === b[i])
}

const SENT_KEY = "ia.push.endpoint"
function noteSent(endpoint: string | null): void {
  try {
    if (endpoint) window.localStorage.setItem(SENT_KEY, endpoint)
    else window.localStorage.removeItem(SENT_KEY)
  } catch {
    // ignore
  }
}

const send = (sub: PushSubscription, events?: PushEventsPatch) =>
  Effect.gen(function* () {
    const keys = sub.toJSON().keys ?? {}
    const device = yield* onHub("hub.push.subscribe", {
      endpoint: sub.endpoint,
      keys: { p256dh: keys["p256dh"] ?? "", auth: keys["auth"] ?? "" },
      name: deviceName(),
      ...(events && { events }),
    })
    noteSent(sub.endpoint)
    return device
  })

export const subscribe = (
  asked: Promise<NotificationPermission>,
): Effect.Effect<PushDevice, PushFailed | CallError<"hub.push.info"> | CallError<"hub.push.subscribe">, AtomRegistry.AtomRegistry> =>
  Effect.gen(function* () {
    if ((yield* browser(() => asked)) !== "granted") return yield* new PushFailed({ message: "The browser wasn't allowed to show the board's notifications." })
    const reg = yield* registration
    if (!reg) return yield* new PushFailed({ message: "The board's service worker isn't running in this browser; reload the page and try again." })
    const { public_key } = yield* callHub("hub.push.info", undefined)
    const had = yield* browser(() => reg.pushManager.getSubscription())
    const kept = had && !sameKey(had, public_key) ? yield* browser(() => had.unsubscribe()).pipe(Effect.as(null)) : had
    const sub = kept ?? (yield* browser(() => reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: fromB64(public_key) })))
    return yield* send(sub, notifySettings().events)
  })

export const unsubscribe = (device: PushDevice | undefined): Effect.Effect<void, PushFailed | CallError<"hub.push.unsubscribe">, AtomRegistry.AtomRegistry> =>
  Effect.gen(function* () {
    const sub = yield* currentSubscription
    if (sub) yield* browser(() => sub.unsubscribe())
    noteSent(null)
    if (device) yield* onHub("hub.push.unsubscribe", { id: device.id })
  })

const resend = Effect.gen(function* () {
  if (pushSupport() !== "ok" || Notification.permission !== "granted") return
  const sub = yield* currentSubscription
  if (!sub) return
  const { public_key, subscriptions } = yield* callHub("hub.push.info", undefined)
  if (subscriptions.some((d) => d.endpoint === sub.endpoint)) return
  const sent = window.localStorage.getItem(SENT_KEY)
  const old = subscriptions.find((d) => d.endpoint === sent)
  if (sent && sent !== sub.endpoint && sameKey(sub, public_key)) {
    yield* send(sub, old?.events ?? notifySettings().events)
    if (old) yield* onHub("hub.push.unsubscribe", { id: old.id })
  } else {
    yield* browser(() => sub.unsubscribe())
    noteSent(null)
  }
})

export function startPush(): void {
  if (!("serviceWorker" in navigator) || !window.isSecureContext || inDesktopApp()) return
  navigator.serviceWorker.register("/sw.js").catch(() => {})
  navigator.serviceWorker.addEventListener("message", (e) => {
    const data: unknown = e.data
    if (typeof data !== "object" || data === null) return
    const type: unknown = Reflect.get(data, "type")
    const taskId: unknown = Reflect.get(data, "task_id")
    const url: unknown = Reflect.get(data, "url")
    if (type === "open-task" && typeof taskId === "string" && taskId) openTask(taskId)
    else if (type === "open" && typeof url === "string") navigate(new URL(url).pathname)
  })
  void runExit(resend)
}
