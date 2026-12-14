import {
  Clock,
  Context,
  Deferred,
  Effect,
  Exit,
  Fiber,
  FileSystem,
  Layer,
  Option,
  PubSub,
  Schedule,
  Schema,
  Scope,
  Semaphore,
  Stream,
  SubscriptionRef,
} from "effect"
import { SecureRandom } from "effect/crypto"
import { Base64 } from "effect/encoding"
import { ChildProcessSpawner } from "effect/process"
import { Socket } from "effect/socket"
import { BrowserClientFrame } from "@huntaway/contracts"
import type { BrowserPage, BrowserRole, BrowserServerFrame, TaskId } from "@huntaway/contracts"
import { browserUrl, PaneJoin } from "@huntaway/shared"
import { toJson } from "../platform/columns.ts"
import { Events } from "../platform/Events.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { isRecord, makeCdp, num, pageOf, str } from "./cdp.ts"
import type { Cdp, CdpError, CdpPage, CdpResult } from "./cdp.ts"
import { lastSaid, startChrome } from "./chrome.ts"
import type { ChromeProcess } from "./chrome.ts"
import { ChromeInstall, ChromeUnavailable } from "./ChromeInstall.ts"
import { history, navigate, pageInfo, preparePage } from "./page.ts"
import type { PageRefused } from "./page.ts"

export class BrowserTicketInvalid extends Schema.TaggedError<BrowserTicketInvalid, { readonly brand: unique symbol }>()("BrowserTicketInvalid", {}) {}

export type BrowserBackend = "headless" | "desktop"
export type BrowserState = BrowserPage & { readonly backend: BrowserBackend; readonly watching: number; readonly dialog: string | null }
export type ViewQuery = { readonly width: number; readonly height: number; readonly url: string | null }
export type ViewStart = { readonly width?: number | undefined; readonly height?: number | undefined; readonly url?: string | undefined }
export const DEFAULT_SIZE = { width: 1280, height: 800 } as const

const BLANK = "about:blank"
const decodeFrame = Schema.decodeUnknownOption(Schema.fromJsonString(BrowserClientFrame))
const decoder = new TextDecoder()

type Size = { readonly width: number; readonly height: number }
type Headless = {
  readonly chrome: number
  readonly targetId: string
  readonly page: CdpPage
  readonly scope: Scope.Closeable
  readonly gone: Deferred.Deferred<void>
}
type Pane = { readonly id: number; readonly page: CdpPage }
type Tab = {
  headless: Headless | null
  desktop: Pane | null
  readonly info: SubscriptionRef.SubscriptionRef<BrowserPage>
  taken: Deferred.Deferred<void>
  usedAt: number
  viewers: number
  dialog: string | null
  readonly size: SubscriptionRef.SubscriptionRef<Size>
}
type Running = { readonly id: number; readonly chrome: ChromeProcess; readonly scope: Scope.Closeable; readonly proxy: string | null }

const setSize = (page: CdpPage, s: Size) =>
  page.send("Emulation.setDeviceMetricsOverride", { width: s.width, height: s.height, deviceScaleFactor: 1, mobile: false }).pipe(Effect.ignore)
export const keptAddress = (url: string) => url === BLANK || (url !== "" && browserUrl(url) === url)
const sizeOf = (w: number, h: number): Size => ({ width: Math.max(200, Math.min(3840, Math.round(w))), height: Math.max(150, Math.min(2160, Math.round(h))) })
const reasonOf = (e: CdpError | PageRefused) => ({ reason: e.reason })

const readSocket = (reader: Socket.Reader, map: (f: string | Uint8Array) => string): Stream.Stream<string> =>
  Stream.fromEffectRepeat(reader.pull).pipe(
    Stream.flattenIterable,
    Stream.map(map),
    Stream.orElseSucceed(() => ""),
    Stream.filter(Boolean),
  )

const refresh = (page: CdpPage, info: SubscriptionRef.SubscriptionRef<BrowserPage>) =>
  Effect.gen(function* () {
    const i = yield* pageInfo(page).pipe(Effect.option)
    if (Option.isNone(i)) return
    const p = yield* SubscriptionRef.get(info)
    const url = keptAddress(i.value.url) ? i.value.url : p.url
    if (url !== p.url || i.value.title !== p.title) yield* SubscriptionRef.set(info, { ...p, url, title: i.value.title })
  })

const createTargetPage = (cdp: Cdp) =>
  Effect.gen(function* () {
    const targetId = str(yield* cdp.send("Target.createTarget", { url: BLANK, newWindow: true }), "targetId")
    const page = pageOf(cdp, str(yield* cdp.send("Target.attachToTarget", { targetId, flatten: true }), "sessionId"))
    yield* preparePage(page)
    return { targetId, page }
  })

export class Browsers extends Context.Service<Browsers>()("huntaway-server/browser/Browsers", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const install = yield* ChromeInstall
    const tasks = yield* Tasks
    const settings = yield* HostSettings
    const events = yield* Events
    const fs = yield* FileSystem.FileSystem
    const random = yield* SecureRandom.SecureRandom
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const layerScope = yield* Effect.scope
    const tabs = new Map<TaskId, Tab>()
    const tickets = new Map<string, { readonly task: TaskId; readonly role: BrowserRole; readonly start: ViewStart; readonly expires: number }>()
    let running: Running | null = null
    let nextPane = 0
    let nextChrome = 0
    let scratches = 0
    let startingHeadless = 0
    const lock = yield* Semaphore.make(1)
    const chromeLock = yield* Semaphore.make(1)
    const profileDir = `${config.dataDir}/browser/profile`

    const touch = (task: TaskId) =>
      Effect.flatMap(Clock.currentTimeMillis, (now) =>
        Effect.sync(() => {
          const t = tabs.get(task)
          if (t) t.usedAt = now
        }),
      )
    const withBothLocks = <A, E, R>(eff: Effect.Effect<A, E, R>) => lock.withPermits(1)(chromeLock.withPermits(1)(eff))

    const tabOf = (task: TaskId) =>
      Effect.gen(function* () {
        const found = tabs.get(task)
        if (found) return found
        const fresh: Tab = {
          headless: null,
          desktop: null,
          info: yield* SubscriptionRef.make<BrowserPage>({ url: BLANK, title: "", loading: false }),
          taken: yield* Deferred.make<void>(),
          usedAt: yield* Clock.currentTimeMillis,
          viewers: 0,
          dialog: null,
          size: yield* SubscriptionRef.make<Size>(DEFAULT_SIZE),
        }
        tabs.set(task, fresh)
        return fresh
      })

    const popups = (r: Running) =>
      Effect.scoped(
        Effect.gen(function* () {
          const sub = yield* r.chrome.cdp.subscribe
          const waiting = new Map<string, string>()
          const take = (targetId: string, opener: string, url: string) =>
            Effect.gen(function* () {
              const to = browserUrl(url)
              if (to === null) {
                waiting.set(targetId, opener)
                return
              }
              waiting.delete(targetId)
              yield* r.chrome.cdp.send("Target.closeTarget", { targetId }).pipe(Effect.ignore)
              const tab = [...tabs.values()].find((t) => t.headless?.targetId === opener)
              if (tab?.headless != null) yield* navigate(tab.headless.page, to).pipe(Effect.ignore, Effect.forkIn(r.scope))
            })
          return yield* PubSub.take(sub).pipe(
            Effect.flatMap((e) => {
              if (e.method === "Target.targetDestroyed") return Effect.sync(() => void waiting.delete(str(e.params, "targetId")))
              const info = isRecord(e.params["targetInfo"]) ? e.params["targetInfo"] : undefined
              if (info === undefined || str(info, "type") !== "page") return Effect.void
              const id = str(info, "targetId")
              if (e.method === "Target.targetCreated" && str(info, "openerId") !== "") return take(id, str(info, "openerId"), str(info, "url"))
              const opener = waiting.get(id)
              return e.method === "Target.targetInfoChanged" && opener !== undefined ? take(id, opener, str(info, "url")) : Effect.void
            }),
            Effect.forever,
          )
        }),
      )

    const chrome = chromeLock.withPermits(1)(
      Effect.gen(function* () {
        const proxy = (yield* settings.get).socks_proxy ?? null
        if (running !== null && (yield* running.chrome.cdp.status) === null && running.proxy === proxy) return running
        if (running !== null) yield* Scope.close(running.scope, Exit.void)
        const executable = yield* install.executable
        yield* fs.makeDirectory(profileDir, { recursive: true }).pipe(Effect.ignore)
        const scope = yield* Scope.fork(layerScope)
        const started = yield* startChrome({ executable, profileDir, sandbox: config.chromeSandbox, proxy }).pipe(
          Scope.provide(scope),
          Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner),
        )
        const alive = yield* started.cdp.send("Browser.getVersion", {}, undefined, "20 seconds").pipe(Effect.result)
        if (alive._tag === "Failure") {
          yield* Scope.close(scope, Exit.void)
          const said = lastSaid(yield* started.stderr)
          const sandbox = /sandbox/iu.test(said) ? " Chrome's sandbox can't start here: set HUNTAWAY_CHROME_SANDBOX=0 in the server's environment." : ""
          return yield* new ChromeUnavailable({ reason: `The headless browser didn't start: ${alive.failure.reason}${said ? ` (${said})` : ""}.${sandbox}` })
        }
        const r: Running = { id: ++nextChrome, chrome: started, scope, proxy }
        running = r
        yield* Effect.andThen(started.cdp.send("Target.setDiscoverTargets", { discover: true }).pipe(Effect.ignore), popups(r)).pipe(Effect.forkIn(scope))
        return r
      }),
    )

    const track = (task: TaskId, page: CdpPage, info: SubscriptionRef.SubscriptionRef<BrowserPage>, headless: boolean) =>
      Effect.gen(function* () {
        const sub = yield* page.subscribe
        const tree = yield* page.send("Page.getFrameTree").pipe(Effect.orElseSucceed((): CdpResult => ({})))
        const mainFrame = isRecord(tree["frameTree"]) && isRecord(tree["frameTree"]["frame"]) ? str(tree["frameTree"]["frame"], "id") : ""
        const title = refresh(page, info)
        const setUrl = (to: string) => (keptAddress(to) ? SubscriptionRef.update(info, (p) => ({ ...p, url: to })) : Effect.void)
        yield* PubSub.take(sub).pipe(
          Effect.flatMap((e) => {
            if (e.sessionId !== page.sessionId) return Effect.void
            const frame = isRecord(e.params["frame"]) ? e.params["frame"] : undefined
            const isMain = str(e.params, "frameId") === mainFrame
            switch (e.method) {
              case "Page.frameNavigated": {
                if (frame === undefined || frame["parentId"] !== undefined) return Effect.void
                const to = str(frame, "unreachableUrl") || `${str(frame, "url")}${str(frame, "urlFragment")}`
                const t = tabs.get(task)
                if (t) t.dialog = null
                return setUrl(to)
              }
              case "Page.navigatedWithinDocument":
                return isMain ? Effect.andThen(setUrl(str(e.params, "url")), title) : Effect.void
              case "Page.frameStartedLoading":
                return isMain ? SubscriptionRef.update(info, (p) => ({ ...p, loading: true })) : Effect.void
              case "Page.frameStoppedLoading":
                return isMain
                  ? Effect.andThen(
                      SubscriptionRef.update(info, (p) => ({ ...p, loading: false })),
                      title,
                    )
                  : Effect.void
              case "Page.domContentEventFired":
                return title
              case "Page.javascriptDialogOpening":
                if (!headless) return Effect.void
                const t = tabs.get(task)
                if (t) t.dialog = `${str(e.params, "type")}: ${str(e.params, "message")}`.slice(0, 500)
                return page.send("Page.handleJavaScriptDialog", { accept: true }).pipe(Effect.ignore)
              default:
                return Effect.void
            }
          }),
          Effect.forever,
          Effect.forkScoped,
        )
        yield* title
      })

    const headlessOf = (task: TaskId, url: string | undefined) =>
      Effect.gen(function* () {
        const proxy = (yield* settings.get).socks_proxy ?? null
        const check = yield* lock.withPermits(1)(
          Effect.gen(function* () {
            const tab = yield* tabOf(task)
            if (tab.desktop !== null) return { _tag: "desktop" as const, page: tab.desktop.page }
            if (
              tab.headless !== null &&
              running !== null &&
              running.id === tab.headless.chrome &&
              running.proxy === proxy &&
              (yield* running.chrome.cdp.status) === null
            )
              return { _tag: "ready" as const, h: tab.headless }
            if (tab.headless !== null) {
              const old = tab.headless
              tab.headless = null
              yield* Scope.close(old.scope, Exit.void)
            }
            startingHeadless++
            return { _tag: "start" as const, tab }
          }),
        )
        if (check._tag === "desktop") return check
        if (check._tag === "ready") return { _tag: "headless" as const, h: check.h, load: null }
        return yield* Effect.gen(function* () {
          const r = yield* chrome
          const { targetId, page: p } = yield* createTargetPage(r.chrome.cdp)
          const scope = yield* Scope.fork(r.scope)
          const gone = yield* Deferred.make<void>()
          yield* Scope.addFinalizer(
            scope,
            Effect.andThen(r.chrome.cdp.send("Target.closeTarget", { targetId }).pipe(Effect.ignore), Deferred.succeed(gone, undefined)),
          )
          return yield* lock
            .withPermits(1)(
              Effect.gen(function* () {
                if (check.tab.desktop !== null) {
                  yield* Scope.close(scope, Exit.void)
                  return { _tag: "desktop" as const, page: check.tab.desktop.page }
                }
                if (
                  check.tab.headless !== null &&
                  running !== null &&
                  running.id === check.tab.headless.chrome &&
                  (yield* running.chrome.cdp.status) === null
                ) {
                  yield* Scope.close(scope, Exit.void)
                  return { _tag: "headless" as const, h: check.tab.headless, load: null }
                }
                const was = (yield* SubscriptionRef.get(check.tab.info)).url
                yield* setSize(p, yield* SubscriptionRef.get(check.tab.size))
                yield* track(task, p, check.tab.info, true).pipe(Scope.provide(scope))
                const h: Headless = { chrome: r.id, targetId, page: p, scope, gone }
                check.tab.headless = h
                return { _tag: "headless" as const, h, load: was !== BLANK && keptAddress(was) ? was : url || null }
              }),
            )
            .pipe(Effect.onExit((ex) => (Exit.isFailure(ex) ? Scope.close(scope, Exit.void) : Effect.void)))
        }).pipe(Effect.ensuring(Effect.sync(() => void startingHeadless--)))
      })

    const page = (task: TaskId, url?: string) =>
      Effect.gen(function* () {
        yield* tasks.get(task)
        yield* touch(task)
        const tab = tabs.get(task)
        if (tab?.desktop != null) return { page: tab.desktop.page, backend: "desktop" as const }
        const got = yield* headlessOf(task, url)
        yield* touch(task)
        if (got._tag === "desktop") return { page: got.page, backend: "desktop" as const }
        if (got.load !== null) yield* navigate(got.h.page, got.load).pipe(Effect.catchTag("PageRefused", () => Effect.void))
        return { page: got.h.page, backend: "headless" as const }
      })

    const closeHeadless = (task: TaskId) =>
      lock.withPermits(1)(
        Effect.gen(function* () {
          const tab = tabs.get(task)
          if (tab?.headless == null) return
          const h = tab.headless
          tab.headless = null
          tab.dialog = null
          yield* Scope.close(h.scope, Exit.void)
        }),
      )

    const reap = Effect.gen(function* () {
      if (running === null) return
      const now = yield* Clock.currentTimeMillis
      for (const [task, t] of tabs) if (t.headless !== null && t.viewers === 0 && now - t.usedAt > 30 * 60_000) yield* closeHeadless(task)
      yield* withBothLocks(
        Effect.gen(function* () {
          if ([...tabs.values()].some((t) => t.headless !== null) || scratches > 0 || startingHeadless > 0 || running === null) return
          const r = running
          running = null
          yield* Scope.close(r.scope, Exit.void)
        }),
      )
    })
    yield* reap.pipe(Effect.repeat(Schedule.spaced("1 minute")), Effect.forkScoped)

    const followProxy = withBothLocks(
      Effect.gen(function* () {
        if (running === null || running.proxy === ((yield* settings.get).socks_proxy ?? null)) return
        const r = running
        running = null
        yield* Scope.close(r.scope, Exit.void)
      }),
    )
    yield* Effect.gen(function* () {
      const watch = yield* events.watch(undefined)
      yield* followProxy
      yield* watch.live.pipe(
        Stream.filter((e) => e.type === "settings_changed"),
        Stream.runForEach(() => followProxy),
      )
    }).pipe(Effect.scoped, Effect.forever, Effect.forkScoped)

    const scratch = <A, E, R>(use: (page: CdpPage) => Effect.Effect<A, E, R>): Effect.Effect<A, E | ChromeUnavailable | CdpError, R> =>
      Effect.acquireUseRelease(
        Effect.sync(() => void scratches++),
        () =>
          Effect.gen(function* () {
            const r = yield* chrome
            const { targetId, page: p } = yield* createTargetPage(r.chrome.cdp)
            return yield* use(p).pipe(Effect.ensuring(r.chrome.cdp.send("Target.closeTarget", { targetId }).pipe(Effect.ignore)))
          }),
        () => Effect.sync(() => void scratches--),
      )

    const ticket = (task: TaskId, role: BrowserRole, start: ViewStart = {}) =>
      Effect.gen(function* () {
        yield* tasks.get(task)
        const now = yield* Clock.currentTimeMillis
        for (const [k, x] of tickets) if (x.expires <= now) tickets.delete(k)
        const t = Array.from(yield* random.randomBytes(24), (b) => b.toString(16).padStart(2, "0")).join("")
        tickets.set(t, { task, role, start, expires: now + 60_000 })
        return t
      })

    const view = (task: TaskId, reader: Socket.Reader, writer: Socket.Writer, query: ViewQuery) =>
      Effect.gen(function* () {
        const say = (frame: BrowserServerFrame) => Effect.flatMap(toJson(frame), (t) => writer.write(t)).pipe(Effect.ignore)
        const tab = yield* tabOf(task)
        if (tab.desktop !== null) return yield* say({ type: "desktop" })
        const progress = yield* Effect.gen(function* () {
          const p = yield* install.installing
          if (p !== null) yield* say({ type: "installing", ...p })
        }).pipe(Effect.repeat(Schedule.spaced("1 second")), Effect.forkScoped)
        const got = yield* page(task, (query.url === null ? null : browserUrl(query.url)) ?? undefined).pipe(Effect.result)
        yield* Fiber.interrupt(progress)
        if (got._tag === "Failure")
          return yield* say({ type: "error", message: got.failure._tag === "TaskNotFound" ? `There's no task ${got.failure.id}.` : got.failure.reason })
        if (got.success.backend === "desktop") return yield* say({ type: "desktop" })
        const h = tab.headless
        const r = running
        if (h === null || r === null) return yield* say({ type: "error", message: "The page has closed." })
        yield* Effect.acquireRelease(
          Effect.sync(() => void tab.viewers++),
          () =>
            Effect.andThen(
              Effect.sync(() => void tab.viewers--),
              touch(task),
            ),
        )
        const cdp = r.chrome.cdp
        const attached = yield* cdp.send("Target.attachToTarget", { targetId: h.targetId, flatten: true }).pipe(Effect.option)
        if (Option.isNone(attached)) return yield* say({ type: "error", message: "The page has closed." })
        const sessionId = str(attached.value, "sessionId")
        const vp = pageOf(cdp, sessionId)
        yield* Effect.addFinalizer(() => cdp.send("Target.detachFromTarget", { sessionId }).pipe(Effect.ignore))

        let inFlight: number | null = null
        let waiting: { readonly data: Uint8Array; readonly ack: number } | null = null
        let sent = false
        let shownSize: Size | null = null
        const ackChrome = (id: number) => (id === -1 ? Effect.void : vp.send("Page.screencastFrameAck", { sessionId: id }).pipe(Effect.ignore))
        const sendFrame = (data: Uint8Array) => {
          sent = true
          return writer.write(data).pipe(Effect.ignore)
        }
        const onFrame = (data: Uint8Array, ack: number): Effect.Effect<void> => {
          if (inFlight === null) {
            inFlight = ack
            return sendFrame(data)
          }
          const drop = waiting ? ackChrome(waiting.ack) : Effect.void
          waiting = { data, ack }
          return drop
        }
        const onAck = (): Effect.Effect<void> => {
          const done = inFlight === null ? Effect.void : ackChrome(inFlight)
          if (waiting === null) {
            inFlight = null
            return done
          }
          const next = waiting
          waiting = null
          inFlight = next.ack
          return Effect.andThen(done, sendFrame(next.data))
        }
        const show = (s: Size) =>
          Effect.gen(function* () {
            if (shownSize !== null && shownSize.width === s.width && shownSize.height === s.height) return
            shownSize = s
            yield* say({ type: "viewport", width: s.width, height: s.height })
            yield* vp.send("Page.stopScreencast").pipe(Effect.ignore)
            yield* vp
              .send("Page.startScreencast", { format: "jpeg", quality: 70, maxWidth: s.width, maxHeight: s.height, everyNthFrame: 1 })
              .pipe(Effect.ignore)
            sent = false
            yield* Effect.gen(function* () {
              yield* Effect.sleep("300 millis")
              if (sent) return
              const shot = yield* vp.send("Page.captureScreenshot", { format: "jpeg", quality: 70 }, "5 seconds").pipe(Effect.option)
              const bytes = Option.isSome(shot) ? Base64.decode(str(shot.value, "data")) : undefined
              if (bytes?._tag === "Success" && !sent) yield* onFrame(bytes.success, -1)
            }).pipe(Effect.forkScoped)
          })
        const resized = (w: number, hgt: number) =>
          Effect.gen(function* () {
            const s = sizeOf(w, hgt)
            yield* setSize(h.page, s)
            yield* SubscriptionRef.set(tab.size, s)
            yield* show(s)
          })

        const sub = yield* cdp.subscribe
        yield* PubSub.take(sub).pipe(
          Effect.flatMap((e) => {
            if (e.sessionId !== sessionId || e.method !== "Page.screencastFrame") return Effect.void
            const bytes = Base64.decode(str(e.params, "data"))
            return bytes._tag === "Success" ? onFrame(bytes.success, num(e.params, "sessionId")) : Effect.void
          }),
          Effect.forever,
          Effect.forkScoped,
        )
        yield* say({ type: "page", ...(yield* SubscriptionRef.get(tab.info)) })
        yield* SubscriptionRef.changes(tab.info).pipe(
          Stream.runForEach((p) => say({ type: "page", ...p })),
          Effect.forkScoped,
        )
        yield* refresh(h.page, tab.info).pipe(Effect.repeat(Schedule.spaced("2 seconds")), Effect.forkScoped)
        yield* vp.send("Page.enable").pipe(Effect.ignore)
        yield* resized(query.width, query.height)
        yield* SubscriptionRef.changes(tab.size).pipe(Stream.runForEach(show), Effect.forkScoped)

        const failed = (e: { readonly reason: string }) => say({ type: "error", message: e.reason })
        const onMessage = (text: string): Effect.Effect<void, never, Scope.Scope> => {
          const m = decodeFrame(text)
          if (Option.isNone(m)) return Effect.void
          const f = m.value
          switch (f.type) {
            case "ack":
              return onAck()
            case "resize":
              return resized(f.width, f.height)
            case "mouse":
              return vp
                .send("Input.dispatchMouseEvent", {
                  type: f.action === "down" ? "mousePressed" : f.action === "up" ? "mouseReleased" : "mouseMoved",
                  x: f.x,
                  y: f.y,
                  button: f.button,
                  buttons: f.buttons,
                  clickCount: f.clickCount,
                  modifiers: f.modifiers,
                })
                .pipe(Effect.ignore)
            case "wheel":
              return vp
                .send("Input.dispatchMouseEvent", { type: "mouseWheel", x: f.x, y: f.y, deltaX: f.dx, deltaY: f.dy, modifiers: f.modifiers })
                .pipe(Effect.ignore)
            case "key": {
              const base = { key: f.key, code: f.code, windowsVirtualKeyCode: f.keyCode, modifiers: f.modifiers }
              const p =
                f.action === "up"
                  ? { type: "keyUp", ...base }
                  : f.text
                    ? { type: "keyDown", ...base, text: f.text, unmodifiedText: f.text }
                    : { type: "rawKeyDown", ...base }
              return vp.send("Input.dispatchKeyEvent", p).pipe(Effect.ignore)
            }
            case "text":
              return vp.send("Input.insertText", { text: f.text }).pipe(Effect.ignore)
            case "navigate": {
              const to = browserUrl(f.url)
              return (
                to === null
                  ? say({ type: "error", message: `${f.url} isn't a web address: only http: and https: pages open here.` })
                  : Effect.andThen(touch(task), navigate(h.page, to).pipe(Effect.mapError(reasonOf), Effect.catch(failed)))
              ).pipe(Effect.forkScoped, Effect.asVoid)
            }
            case "go":
              return f.go === "stop"
                ? h.page.send("Page.stopLoading").pipe(Effect.ignore)
                : Effect.andThen(touch(task), history(h.page, f.go).pipe(Effect.mapError(reasonOf), Effect.catch(failed))).pipe(
                    Effect.forkScoped,
                    Effect.asVoid,
                  )
          }
          return Effect.void
        }

        return yield* Effect.raceAll([
          readSocket(reader, (f) => (typeof f === "string" ? f : decoder.decode(f))).pipe(Stream.runForEach(onMessage)),
          Effect.andThen(Deferred.await(tab.taken), say({ type: "desktop" })),
          Effect.andThen(
            Effect.raceFirst(Deferred.await(h.gone), Effect.asVoid(cdp.closed)),
            writer.write(new Socket.CloseEvent(1012, "the page closed")).pipe(Effect.ignore),
          ),
        ])
      })

    const attachDesktop = (task: TaskId, reader: Socket.Reader, writer: Socket.Writer) =>
      Effect.gen(function* () {
        const join = new PaneJoin()
        const cdp = yield* makeCdp(
          (m) => writer.write(m).pipe(Effect.ignore),
          readSocket(reader, (f) => join.push(f) ?? ""),
          Effect.succeed("the desktop app's browser pane closed"),
        )
        const pane: Pane = { id: ++nextPane, page: pageOf(cdp, undefined) }
        if ((yield* preparePage(pane.page).pipe(Effect.result))._tag === "Failure") return
        const its = yield* pageInfo(pane.page).pipe(Effect.orElseSucceed(() => ({ url: "", title: "" })))
        const before = yield* lock.withPermits(1)(
          Effect.gen(function* () {
            const tab = yield* tabOf(task)
            const was = (yield* SubscriptionRef.get(tab.info)).url
            const old = tab.headless
            yield* Deferred.succeed(tab.taken, undefined)
            tab.taken = yield* Deferred.make<void>()
            tab.desktop = pane
            tab.headless = null
            if (old !== null) yield* Scope.close(old.scope, Exit.void)
            return { tab, was, hadHeadless: old !== null }
          }),
        )
        yield* Effect.addFinalizer(() => Effect.sync(() => void (before.tab.desktop?.id === pane.id && (before.tab.desktop = null))))
        yield* track(task, pane.page, before.tab.info, false)
        if (before.hadHeadless && before.was !== BLANK && keptAddress(before.was) && before.was !== its.url)
          yield* navigate(pane.page, before.was).pipe(Effect.ignore)
        yield* touch(task)
        yield* cdp.closed
      })

    const serve = <E>(t: string, query: ViewQuery, upgrade: Effect.Effect<Socket.Socket, E>): Effect.Effect<void, BrowserTicketInvalid | E, Scope.Scope> =>
      Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis
        const found = tickets.get(t)
        tickets.delete(t)
        if (found === undefined || found.expires <= now) return yield* new BrowserTicketInvalid()
        const socket = yield* upgrade
        const reader = yield* socket.reader.pipe(Effect.orDie)
        const writer = yield* socket.writer
        if (found.role === "desktop") return yield* attachDesktop(found.task, reader, writer)
        const { width, height, url } = found.start
        return yield* view(found.task, reader, writer, {
          width: width !== undefined && width > 0 ? width : query.width,
          height: height !== undefined && height > 0 ? height : query.height,
          url: url || query.url,
        })
      })

    return {
      page,
      scratch,
      state: (task: TaskId): Effect.Effect<BrowserState | null> =>
        Effect.gen(function* () {
          const t = tabs.get(task)
          if (!t || (t.desktop === null && t.headless === null)) return null
          return {
            ...(yield* SubscriptionRef.get(t.info)),
            backend: t.desktop !== null ? "desktop" : "headless",
            watching: t.viewers + (t.desktop !== null ? 1 : 0),
            dialog: t.dialog,
          }
        }),
      close: closeHeadless,
      takeDialog: (task: TaskId) =>
        Effect.sync(() => {
          const t = tabs.get(task)
          if (!t || t.dialog === null) return null
          const d = t.dialog
          t.dialog = null
          return d
        }),
      reap,
      openPages: Effect.gen(function* () {
        if (running === null) return 0
        const got = yield* running.chrome.cdp.send("Target.getTargets").pipe(Effect.orElseSucceed((): CdpResult => ({})))
        return (Array.isArray(got["targetInfos"]) ? got["targetInfos"] : []).filter((t) => isRecord(t) && str(t, "type") === "page" && str(t, "url") !== BLANK)
          .length
      }),
      installing: install.installing,
      ticket,
      serve,
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
