import { Console, Effect, Fiber, FiberSet, FileSystem, Option, Path, Predicate, Ref, Schema, Stream, SubscriptionRef } from "effect"
import type { Digest } from "effect/crypto"
import type { HttpClient } from "effect/http"
import type { ChildProcessSpawner } from "effect/process"
import { app, BrowserWindow, ipcMain, Menu, session, shell } from "electron"
import type { IpcMainEvent, IpcMainInvokeEvent, MenuItemConstructorOptions, WebContents } from "electron"
import { assetPlatform, RELEASE_REPO, shellChange, updateKind } from "../shared/versions.ts"
import type { UpdateKind } from "../shared/versions.ts"
import { Desktop, releaseUpdatesOff } from "./Desktop.ts"
import { makeForwards } from "./forwards.ts"
import { errorPage, progressPage, progressScript } from "./pages.ts"
import type { ProgressState } from "./pages.ts"
import { registerPaneDebugger } from "./paneDebugger.ts"
import { Servers, ServerUnavailable } from "./Servers.ts"
import { updateShell } from "./shellUpdate.ts"
import type { Progress } from "./shellUpdate.ts"
import { shellStamp } from "./stamp.ts"
import { titleBarOptions } from "./titleBar.ts"
import {
  badgeCount,
  boardUrlPath,
  BROWSER_PERMISSIONS,
  isBrowsable,
  isWebUrl,
  originOf,
  paneIsLocal,
  paneProxy,
  relaunchHeading,
  RETRY_URL,
  SKIP_BACKUP_URL,
  windowsToReopen,
} from "./urls.ts"

const BROWSER_PARTITION = "persist:huntaway-browser"
const Json = Schema.fromJsonString(Schema.Unknown)
type Needs = Desktop | Servers | FileSystem.FileSystem | Path.Path | Digest.Digest | HttpClient.HttpClient | ChildProcessSpawner.ChildProcessSpawner
type Showing = "board" | "progress" | "error"

const versionOf = (v: unknown) => (Predicate.hasProperty(v, "version") && typeof v.version === "string" ? v.version : null)
const bootView = (): { readonly running: string | null; readonly chosen: string | null } | null => {
  const boot: unknown = Reflect.get(globalThis, "huntawayBoot")
  if (!Predicate.hasProperty(boot, "choose") || !Predicate.isFunction(boot.choose)) return null
  return { running: versionOf(Predicate.hasProperty(boot, "running") ? boot.running : null), chosen: versionOf(Reflect.apply(boot.choose, boot, [])) }
}
const loadUrl = (win: BrowserWindow, url: string) =>
  Effect.tryPromise({ try: () => win.loadURL(url), catch: String }).pipe(
    Effect.tapError((e) => Console.error(`couldn't load ${url.slice(0, 80)}: ${e}`)),
    Effect.ignore,
  )
const senderOrigin = (event: IpcMainEvent | IpcMainInvokeEvent) => originOf(event.senderFrame?.url ?? "")
const openExternalIfWeb = (url: string) => {
  if (isWebUrl(url)) shell.openExternal(url).catch(() => undefined)
}

export const runWindows = Effect.gen(function* () {
  const [desktop, servers, fs, path] = yield* Effect.all([Desktop, Servers, FileSystem.FileSystem, Path.Path], { concurrency: 1 })
  const run = yield* FiberSet.makeRuntime<Needs>()
  const runPromise = yield* FiberSet.makeRuntimePromise<Needs>()

  const boards = new Set<BrowserWindow>()
  const wanted = new WeakMap<BrowserWindow, string>()
  const showing = new WeakMap<BrowserWindow, Showing>()
  const heading = yield* Ref.make("Starting Huntaway")
  const boardOrigin = yield* Ref.make<string | null>(null)
  const relaunching = yield* Ref.make(false)
  const updatingShell = yield* Ref.make(false)
  const windowsFile = path.join(app.getPath("userData"), "relaunch-windows.json")
  const startStamp = yield* shellStamp(desktop.shellDir, desktop.electronVersion).pipe(
    Effect.orElseSucceed(() => ""),
    Effect.forkScoped,
  )
  const shellUpdateKind: Effect.Effect<UpdateKind | null> = releaseUpdatesOff(desktop) ? Effect.succeed(null) : Effect.map(servers.installKind, updateKind)

  const openBoards = () => [...boards].filter((w) => !w.isDestroyed())
  const onAppPage = (w: BrowserWindow) => showing.get(w) === "error" || showing.get(w) === "progress"
  const origin = () => Ref.getUnsafe(boardOrigin)
  const wantedPath = (w: BrowserWindow) => boardUrlPath(w.webContents.getURL(), origin()) ?? wanted.get(w) ?? "/"
  const eachBoard = (fn: (w: BrowserWindow) => Effect.Effect<void, never, Needs>, pred: (w: BrowserWindow) => boolean = () => true) =>
    Effect.forEach(openBoards().filter(pred), fn, { concurrency: "unbounded", discard: true })

  const showError = (win: BrowserWindow, error: ServerUnavailable) =>
    Effect.gen(function* () {
      if (win.isDestroyed()) return
      wanted.set(win, wantedPath(win))
      showing.set(win, "error")
      yield* loadUrl(
        win,
        errorPage({ message: error.message, title: error.title, backup: error.backup, log: yield* servers.log, configPath: desktop.configPath }),
      )
    })

  const progressState = Effect.gen(function* () {
    const { step, detail, share, log } = yield* SubscriptionRef.get(servers.startup)
    return { heading: yield* Ref.get(heading), step, detail, share, log } satisfies ProgressState
  })

  const pushProgress = (win: BrowserWindow, state: ProgressState) =>
    win.isDestroyed() || showing.get(win) !== "progress" || win.webContents.isLoading()
      ? Effect.void
      : progressScript(state).pipe(
          Effect.flatMap((s) => Effect.tryPromise({ try: () => win.webContents.executeJavaScript(s), catch: String })),
          Effect.ignore,
        )

  const showProgress = (win: BrowserWindow) =>
    Effect.gen(function* () {
      if (win.isDestroyed()) return
      if (showing.get(win) === "progress") {
        yield* pushProgress(win, yield* progressState)
        return
      }
      wanted.set(win, wantedPath(win))
      showing.set(win, "progress")
      yield* loadUrl(win, yield* progressPage(yield* progressState))
    })

  const load = (win: BrowserWindow) =>
    Effect.gen(function* () {
      const progress = yield* SubscriptionRef.changes(servers.starting).pipe(
        Stream.filter(Boolean),
        Stream.runHead,
        Effect.timeoutOrElse({ duration: "300 millis", orElse: () => Effect.succeedNone }),
        Effect.andThen(showProgress(win)),
        Effect.forkChild,
      )
      const found = yield* Effect.result(servers.resolve)
      yield* Fiber.interrupt(progress)
      if (found._tag === "Failure") {
        yield* showError(win, found.failure)
        return
      }
      const ui = desktop.devUrl ?? found.success.base
      const uiOrigin = originOf(ui)
      yield* Ref.set(boardOrigin, uiOrigin)
      if (win.isDestroyed() || uiOrigin === null) return
      const at = wanted.get(win) ?? "/"
      const url = URL.canParse(at, ui) ? new URL(at, ui) : null
      if (url?.origin !== uiOrigin) {
        yield* showError(win, new ServerUnavailable({ message: `Not a page of the board: ${at}`, title: null, backup: null }))
        return
      }
      if (found.success.token !== "") url.searchParams.set("token", found.success.token)
      showing.set(win, "board")
      yield* loadUrl(win, url.href)
    })

  const reloadErrored = Effect.suspend(() => eachBoard(load, onAppPage))

  const saveAndQuitProgress = (savedHeading: string, quittingHeading: string) =>
    Effect.gen(function* () {
      yield* Schema.encodeEffect(Json)({ windows: openBoards().map(wantedPath), heading: savedHeading }).pipe(
        Effect.orDie,
        Effect.flatMap((text) => fs.writeFileString(windowsFile, text)),
        Effect.catch((e) => Console.error(`couldn't save the windows to open after the relaunch: ${e.message}`)),
      )
      yield* Ref.set(heading, quittingHeading)
      yield* servers.setStep({ step: "Restarting the app", detail: null, share: null })
      yield* eachBoard(showProgress)
    })

  const relaunch = Effect.gen(function* () {
    if (yield* Ref.getAndSet(relaunching, true)) return
    yield* saveAndQuitProgress("Restarting Huntaway", "Restarting Huntaway")
    if (desktop.launcher !== null) app.relaunch({ execPath: desktop.launcher, args: process.argv.slice(2) })
    else if (desktop.appimage !== null) app.relaunch({ execPath: desktop.appimage, args: process.argv.slice(1) })
    else app.relaunch()
    app.quit()
  })

  const checkShell = Effect.gen(function* () {
    const boot = bootView()
    const stampNow = boot?.running == null ? Option.getOrNull(yield* Effect.option(shellStamp(desktop.shellDir, desktop.electronVersion))) : null
    const why = shellChange({ boot, stampNow, startStamp: yield* Fiber.join(startStamp) })
    if (why === null || (yield* Ref.get(relaunching))) return
    yield* Console.log(`${why}; relaunching`)
    yield* relaunch
  })

  const attachBrowser = (win: BrowserWindow) => {
    const pages = session.fromPartition(BROWSER_PARTITION)
    pages.setPermissionRequestHandler((_c, p, cb) => cb(BROWSER_PERMISSIONS.has(p)))
    pages.setPermissionCheckHandler((_c, p) => BROWSER_PERMISSIONS.has(p))
    win.webContents.on("will-attach-webview", (event, prefs, params) => {
      const board = origin()
      if (board === null || originOf(win.webContents.getURL()) !== board || !isBrowsable(params.src ?? "")) {
        event.preventDefault()
        return
      }
      delete prefs.preload
      Object.assign(prefs, {
        nodeIntegration: false,
        nodeIntegrationInSubFrames: false,
        contextIsolation: true,
        sandbox: true,
        webSecurity: true,
        partition: BROWSER_PARTITION,
      })
    })
    win.webContents.on("did-attach-webview", (_e, guest: WebContents) => {
      guest.setWindowOpenHandler(({ url }) => {
        if (isBrowsable(url)) guest.loadURL(url).catch(() => undefined)
        else openExternalIfWeb(url)
        return { action: "deny" }
      })
      guest.on("will-navigate", (event, url) => {
        if (isBrowsable(url)) return
        event.preventDefault()
        openExternalIfWeb(url)
      })
    })
  }

  const createWindow = (at = "/"): Effect.Effect<void, never, Needs> =>
    Effect.gen(function* () {
      const from = BrowserWindow.getFocusedWindow()
      const place = from !== null && boards.has(from) && !from.isMaximized() && !from.isFullScreen() ? from.getBounds() : null
      const win = new BrowserWindow({
        width: place?.width ?? 1440,
        height: place?.height ?? 900,
        ...(place === null ? {} : { x: place.x + 30, y: place.y + 30 }),
        minWidth: 900,
        minHeight: 600,
        backgroundColor: "#0b0b0e",
        autoHideMenuBar: true,
        title: "Huntaway",
        ...titleBarOptions(desktop.platform, desktop.desktopEnv),
        webPreferences: {
          contextIsolation: true,
          sandbox: true,
          nodeIntegrationInSubFrames: true,
          webviewTag: true,
          preload: path.join(desktop.shellDir, "preload.cjs"),
        },
      })
      boards.add(win)
      yield* servers.setWindows(openBoards().length)
      win.on("closed", () => {
        boards.delete(win)
        run(servers.setWindows(openBoards().length))
      })
      wanted.set(win, at)
      win.webContents.setWebRTCIPHandlingPolicy("disable_non_proxied_udp")
      attachBrowser(win)
      win.webContents.on("did-finish-load", () => {
        if (showing.get(win) === "progress") run(Effect.flatMap(progressState, (s) => pushProgress(win, s)))
        else if (!onAppPage(win)) run(checkShell)
      })
      win.webContents.setWindowOpenHandler(({ url }) => {
        const page = boardUrlPath(url, origin())
        if (page !== null) run(createWindow(page))
        else openExternalIfWeb(url)
        return { action: "deny" }
      })
      win.webContents.on("will-navigate", (event, url) => {
        if (url === RETRY_URL || url === SKIP_BACKUP_URL) {
          event.preventDefault()
          run((url === SKIP_BACKUP_URL ? servers.skipBackupOnce : Effect.void).pipe(Effect.andThen(reloadErrored)))
          return
        }
        const board = origin()
        if (board !== null && originOf(url) !== board) {
          event.preventDefault()
          openExternalIfWeb(url)
        }
      })
      yield* load(win)
    })

  const updateOwnPackage = (event: IpcMainInvokeEvent) =>
    Effect.gen(function* () {
      const [target, kind] = [yield* servers.target, yield* shellUpdateKind]
      if (kind === null || Option.isNone(target)) return { error: "This app can't install its own package." }
      if (senderOrigin(event) !== origin()) return { error: "Only the board can update the app." }
      if (yield* Ref.getAndSet(updatingShell, true)) return { error: "The app is already being updated." }
      const sender = event.sender
      let sent = 0
      const progress = (p: Progress) =>
        Effect.gen(function* () {
          const now = yield* Effect.clockWith((clock) => clock.currentTimeMillis)
          if (p.phase === "downloading" && p.bytes !== undefined && p.bytes !== 0 && p.bytes !== p.total && now - sent < 200) return
          sent = now
          if (!sender.isDestroyed()) sender.send("huntaway:update-shell-progress", p)
        })
      const result = yield* updateShell({
        kind,
        appimage: desktop.appimage,
        base: target.value.base,
        token: target.value.token,
        current: desktop.appVersion,
        api: desktop.releaseApi,
        repo: desktop.releaseUpdates?.trim() || RELEASE_REPO,
        platform: assetPlatform(desktop.platform, desktop.arch),
        tmpdir: app.getPath("temp"),
        onProgress: progress,
      }).pipe(Effect.result)
      if (result._tag === "Failure") {
        yield* Console.error(`updating the desktop app failed: ${result.failure.message}`)
        yield* Ref.set(updatingShell, false)
        return { error: result.failure.message }
      }
      const version = result.success
      yield* Console.log(`installed the desktop app v${version}; relaunching`)
      yield* progress({ phase: "restarting", version })
      yield* Ref.set(relaunching, true)
      yield* saveAndQuitProgress(`Starting Huntaway ${version}`, `Installing Huntaway ${version}`)
      if (kind === "appimage" && desktop.appimage !== null) app.relaunch({ execPath: desktop.appimage, args: process.argv.slice(1) })
      else app.relaunch()
      app.quit()
      return { version }
    })

  const onChannels: Array<string> = []
  const handleChannels: Array<string> = []
  const onIpc = (ch: string, fn: (event: IpcMainEvent, ...args: Array<unknown>) => void) => {
    onChannels.push(ch)
    ipcMain.on(ch, fn)
  }
  const handleIpc = (ch: string, fn: (event: IpcMainInvokeEvent, ...args: Array<unknown>) => unknown) => {
    handleChannels.push(ch)
    ipcMain.handle(ch, fn)
  }

  onIpc("huntaway:badge", (_e, n) => app.setBadgeCount(badgeCount(n)))
  onIpc("huntaway:focus", (event) => {
    const win = BrowserWindow.fromWebContents(event.sender)
    if (win === null) return
    if (win.isMinimized()) win.restore()
    win.show()
    win.focus()
  })
  onIpc("huntaway:open-window", (event, at) => {
    const board = origin()
    if (typeof at !== "string" || !at.startsWith("/") || board === null || senderOrigin(event) !== board) return
    const page = URL.canParse(at, board) ? boardUrlPath(new URL(at, board).href, board) : null
    if (page !== null) run(createWindow(page))
  })
  onIpc("huntaway:shell-update-kind", (event) => {
    run(Effect.map(shellUpdateKind, (kind) => void (event.returnValue = kind)))
  })
  handleIpc("huntaway:browser-proxy", (event, given) => {
    const [board, proxy] = [origin(), paneProxy(given)]
    if (!paneIsLocal(desktop.file) || board === null || senderOrigin(event) !== board || proxy === undefined) return false
    const pages = session.fromPartition(BROWSER_PARTITION)
    return pages
      .setProxy(proxy === null ? { mode: "direct" } : { mode: "fixed_servers", proxyRules: proxy })
      .then(() => pages.closeAllConnections())
      .then(
        () => true,
        () => false,
      )
  })
  handleIpc("huntaway:update-shell", (event) => runPromise(updateOwnPackage(event)))
  const forwards = yield* makeForwards
  handleIpc("huntaway:forward-port", (event, address, port, host) => {
    const board = origin()
    return board === null || senderOrigin(event) !== board
      ? { error: "Only the board can forward a port." }
      : runPromise(forwards.forward(board, address, port, host))
  })
  const unregisterPane = registerPaneDebugger(origin, senderOrigin, runPromise, paneIsLocal(desktop.file))
  yield* Effect.addFinalizer(() =>
    Effect.sync(() => {
      unregisterPane()
      for (const ch of onChannels) ipcMain.removeAllListeners(ch)
      for (const ch of handleChannels) ipcMain.removeHandler(ch)
    }),
  )

  const mac = desktop.platform === "darwin"
  const template: Array<MenuItemConstructorOptions> = [
    ...(mac ? [{ role: "appMenu" as const }] : []),
    {
      label: "File",
      submenu: [
        { label: "New Window", accelerator: "CmdOrCtrl+Shift+N", click: () => run(createWindow()) },
        { type: "separator" },
        mac ? { role: "close" } : { role: "quit" },
      ],
    },
    { role: "editMenu" },
    { role: "viewMenu" },
    { role: "windowMenu" },
  ]
  Menu.setApplicationMenu(Menu.buildFromTemplate(template))

  app.on("second-instance", () => run(createWindow()))
  app.on("window-all-closed", () => {
    if (!mac) app.quit()
  })
  app.on("activate", () => {
    if (openBoards().length === 0) run(createWindow())
  })
  app.on("before-quit", (event) => {
    if (!servers.runningNow()) return
    event.preventDefault()
    run(servers.quit(Effect.sync(() => app.quit())))
  })

  let lastView: { readonly step: string; readonly detail: string | null; readonly share: number | null } | null = null
  yield* SubscriptionRef.changes(servers.startup).pipe(
    Stream.runForEach(({ step, detail, share }) =>
      Effect.gen(function* () {
        const state = yield* progressState
        yield* eachBoard(
          (w) => pushProgress(w, state),
          (w) => showing.get(w) === "progress",
        )
        if (lastView?.step !== step || lastView.detail !== detail || lastView.share !== share) {
          lastView = { step, detail, share }
          for (const w of openBoards()) if (showing.get(w) === "board" && !w.webContents.isLoading()) w.webContents.send("huntaway:server-progress", lastView)
        }
      }),
    ),
    Effect.forkScoped,
  )
  yield* Stream.fromPubSub(servers.news).pipe(
    Stream.runForEach((news) => (news._tag === "Up" ? reloadErrored : eachBoard((w) => showError(w, news.error)))),
    Effect.forkScoped,
  )

  const saved = yield* fs.readFileString(windowsFile).pipe(Effect.option)
  if (Option.isSome(saved)) yield* fs.remove(windowsFile, { force: true }).pipe(Effect.ignore)
  const savedValue = Option.isSome(saved) ? Option.getOrUndefined(yield* Schema.decodeEffect(Json)(saved.value).pipe(Effect.option)) : undefined
  yield* Ref.set(heading, relaunchHeading(savedValue) ?? "Starting Huntaway")
  const [first = "/", ...more] = windowsToReopen(savedValue)
  yield* createWindow(first)
  yield* Effect.forEach(more, (at) => createWindow(at), { concurrency: 1, discard: true })
  return yield* Effect.never
})
