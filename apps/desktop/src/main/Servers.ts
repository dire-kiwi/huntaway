import { Clock, Console, Context, Deferred, Effect, FileSystem, Layer, Option, Path, PubSub, Ref, Schema, SubscriptionRef, SynchronizedRef } from "effect"
import type { StartupStep } from "@huntaway/contracts"
import type { Digest } from "effect/crypto"
import type { HttpClient } from "effect/http"
import type { ChildProcessSpawner } from "effect/process"
import { chooseServer, parseVersion, releaseEnv, serverExe, serverFiles } from "../shared/versions.ts"
import { markVersionBad, readAppState } from "./appState.ts"
import { Desktop } from "./Desktop.ts"
import { BackupFailure, NoServer, StartFailed, startWithFallback } from "./fallback.ts"
import { healthy } from "./health.ts"
import { installKindOf, serverPath } from "./install.ts"
import { appStep, serverStep } from "./progress.ts"
import type { StartupView } from "./progress.ts"
import { protocolLine, spawnServer, startupStep } from "./ServerProcess.ts"
import type { ServerHandle } from "./ServerProcess.ts"
import { frameStamp } from "./stamp.ts"

export interface Target {
  readonly base: string
  readonly token: string
}

export class ServerUnavailable extends Schema.TaggedError<ServerUnavailable, { readonly brand: unique symbol }>()("ServerUnavailable", {
  message: Schema.String,
  title: Schema.NullOr(Schema.String),
  backup: Schema.NullOr(BackupFailure),
}) {}

export type ServerNews = { readonly _tag: "Up" } | { readonly _tag: "Down"; readonly error: ServerUnavailable }
export interface Startup extends StartupView {
  readonly log: ReadonlyArray<string>
}
interface ServerChoice {
  readonly bin: string
  readonly version: string | null
  readonly bundled: boolean
}

export const LOG_LINES = 40
export const READY_TIMEOUT_MS = 15_000
type Needs = ChildProcessSpawner.ChildProcessSpawner | HttpClient.HttpClient | FileSystem.FileSystem | Path.Path | Digest.Digest

const unavailable = (error: { readonly message: string; readonly backup?: BackupFailure | null }, title: string | null = null) =>
  new ServerUnavailable({ message: error.message, title, backup: error.backup ?? null })

export class Servers extends Context.Service<
  Servers,
  {
    readonly resolve: Effect.Effect<Target, ServerUnavailable>
    readonly prestart: Effect.Effect<void>
    readonly starting: SubscriptionRef.SubscriptionRef<boolean>
    readonly installKind: Effect.Effect<string | null>
    readonly target: Effect.Effect<Option.Option<Target>>
    readonly news: PubSub.PubSub<ServerNews>
    readonly setWindows: (count: number) => Effect.Effect<void>
    readonly skipBackupOnce: Effect.Effect<void>
    readonly log: Effect.Effect<ReadonlyArray<string>>
    readonly startup: SubscriptionRef.SubscriptionRef<Startup>
    readonly setStep: (view: StartupView) => Effect.Effect<void>
    readonly runningNow: () => boolean
    readonly quit: (then: Effect.Effect<void>) => Effect.Effect<boolean>
  }
>()("huntaway-desktop/main/Servers") {
  static readonly layer = Layer.effect(
    Servers,
    Effect.gen(function* () {
      const [desktop, fs, path] = yield* Effect.all([Desktop, FileSystem.FileSystem, Path.Path], { concurrency: 1 })
      const context = yield* Effect.context<Needs>()
      const layerScope = yield* Effect.scope

      const news = yield* PubSub.unbounded<ServerNews>()
      const server = yield* Ref.make<Option.Option<ServerHandle>>(Option.none())
      const stopping = yield* Ref.make(false)
      const failed = yield* Ref.make<ReadonlyArray<string>>([])
      const startup = yield* SubscriptionRef.make<Startup>({ ...appStep("Starting the server"), log: [] })
      const skipBackup = yield* Ref.make(false)
      const restarts = yield* Ref.make<ReadonlyArray<number>>([])
      const windows = yield* Ref.make(0)
      const target = yield* Ref.make<Option.Option<Target>>(Option.none())
      const resolving = yield* SynchronizedRef.make<Option.Option<Deferred.Deferred<Target, ServerUnavailable>>>(Option.none())
      const early = yield* Ref.make<Option.Option<Deferred.Deferred<Target, ServerUnavailable>>>(Option.none())
      const starting = yield* SubscriptionRef.make(false)

      const exe = serverExe(desktop.platform)
      const appDir = path.join(desktop.dataDir, "app")
      const base = `http://127.0.0.1:${desktop.port}`
      const isFile = (f: string) =>
        fs.stat(f).pipe(
          Effect.map((i) => i.type === "File"),
          Effect.orElseSucceed(() => false),
        )
      const keep = (line: string) => SubscriptionRef.update(startup, (s) => ({ ...s, log: [...s.log, line].slice(-LOG_LINES) }))
      const setStep = (view: StartupView) => SubscriptionRef.update(startup, (s) => ({ ...s, ...view }))
      const note = (line: string) => Console.error(line).pipe(Effect.andThen(keep(line)))
      const readToken = fs.readFileString(path.join(desktop.dataDir, "auth_token")).pipe(
        Effect.map((t) => t.trim()),
        Effect.orElseSucceed(() => ""),
      )
      const checkPort = (onErr: boolean) => healthy(base, desktop.port, 3).pipe(Effect.orElseSucceed(() => onErr))

      const installKind = yield* Effect.cached(desktop.resourcesDir === null ? Effect.succeed(null) : installKindOf(desktop))
      if (desktop.resourcesDir !== null) yield* installKind.pipe(Effect.forkIn(layerScope))

      const releaseVars = yield* Effect.cached(
        Effect.gen(function* () {
          if (desktop.resourcesDir === null) return {}
          const [shell, install] = yield* Effect.all(
            [
              frameStamp(path.join(desktop.appPath, "dist"), desktop.electronVersion).pipe(
                Effect.tapError((e) => Console.error(`couldn't stamp the app's frame: ${e.message}`)),
                Effect.orElseSucceed(() => ""),
              ),
              installKind,
            ],
            { concurrency: "unbounded" },
          )
          return releaseEnv({
            releaseUpdates: desktop.releaseUpdates,
            version: desktop.appVersion,
            shell,
            install: install ?? "other",
            bundled: path.join(desktop.resourcesDir, exe),
          })
        }),
      )
      const loginPath = yield* Effect.cached(serverPath(desktop))

      const serverEnv = Effect.gen(function* () {
        const once = yield* Ref.getAndSet(skipBackup, false)
        const [PATH, release] = yield* Effect.all([loginPath, releaseVars], { concurrency: "unbounded" })
        return {
          PATH,
          ...release,
          ...(desktop.file.skipDbBackup ? { HUNTAWAY_SKIP_DB_BACKUP: "1" } : {}),
          ...(once ? { HUNTAWAY_SKIP_DB_BACKUP_ONCE: "1" } : {}),
        }
      })

      const findServer = (skip: ReadonlyArray<string>) =>
        Effect.gen(function* () {
          if (desktop.serverBin !== null && (yield* fs.exists(desktop.serverBin).pipe(Effect.orElseSucceed(() => false))))
            return { bin: desktop.serverBin, version: null, bundled: false } satisfies ServerChoice
          if (desktop.resourcesDir !== null) {
            const state = yield* readAppState(appDir)
            const installed = new Set<string>()
            for (const v of [state["trying"], state["current"], state["previous"]]) {
              if (
                typeof v === "string" &&
                parseVersion(v) !== null &&
                (yield* Effect.forEach(serverFiles(exe), (f) => isFile(path.join(appDir, v, f)), { concurrency: 1 })).every(Boolean)
              )
                installed.add(v)
            }
            const version = chooseServer({ state, minVersion: desktop.appVersion, skip, installed: (v) => installed.has(v) })
            if (version !== null) return { bin: path.join(appDir, version, exe), version, bundled: false } satisfies ServerChoice
            const bundled = path.join(desktop.resourcesDir, exe)
            if (yield* isFile(bundled)) return { bin: bundled, version: null, bundled: true } satisfies ServerChoice
          }
          if (desktop.checkoutRoot !== null && (yield* isFile(path.join(desktop.checkoutRoot, "apps", "server", "node_modules", "effect", "package.json"))))
            return { bin: path.join(desktop.checkoutRoot, "apps", "server", "bin", "huntaway"), version: null, bundled: false } satisfies ServerChoice
          return yield* new NoServer({ message: "Could not find the huntaway server. Run `pnpm install` at the top of the checkout." })
        })

      const saveBad = (v: string) =>
        note(`marking huntaway ${v} bad`).pipe(
          Effect.andThen(markVersionBad(appDir, v)),
          Effect.catch((e) => note(`couldn't save that in ${path.join(appDir, "state.json")}: ${e.message}`)),
        )

      const serverArgs = (): ReadonlyArray<string> => [
        "serve",
        "--port",
        String(desktop.port),
        ...(desktop.dataDirGiven ? ["--data-dir", desktop.dataDir] : []),
        ...(desktop.file.host === null ? [] : ["--host", desktop.file.host]),
      ]

      const startOne = (choice: ServerChoice, lateReady: Effect.Effect<void, never, Needs>) =>
        Effect.gen(function* () {
          const what = choice.version === null ? (choice.bundled ? " bundled with the app" : "") : ` ${choice.version}`
          yield* Console.log(`starting the huntaway server${what}: ${choice.bin}`)
          yield* setStep(appStep(`Starting the server${what}`))
          const env = yield* serverEnv
          const heard = yield* Ref.make(yield* Clock.currentTimeMillis)
          const hear = Effect.flatMap(Clock.currentTimeMillis, (now) => Ref.set(heard, now))
          const step = yield* Ref.make<StartupStep | null>(null)
          const watchBackup = (backup: StartupStep, file: string) =>
            Effect.gen(function* () {
              for (let last = -1; ;) {
                yield* Effect.sleep("250 millis")
                if ((yield* Ref.get(step)) !== backup) return
                const size = yield* fs.stat(file).pipe(
                  Effect.map((i) => Number(i.size)),
                  Effect.orElseSucceed(() => 0),
                )
                if (size === last) continue
                last = size
                yield* hear
                yield* setStep(serverStep(backup, size))
              }
            })
          const onLine = (stream: "stdout" | "stderr", line: string) =>
            Effect.gen(function* () {
              yield* stream === "stdout" ? Console.log(line) : Console.error(line)
              if (line.trim() !== "" && !(stream === "stdout" && protocolLine(line))) yield* keep(line)
              if (stream !== "stdout") return
              if (line.includes("HUNTAWAY_READY ")) yield* setStep(appStep("Opening the board"))
              const said = yield* startupStep(line)
              if (Option.isNone(said)) return
              yield* hear
              yield* Ref.set(step, said.value)
              yield* setStep(serverStep(said.value))
              if (said.value.step === "backup" && said.value.file !== undefined) yield* watchBackup(said.value, said.value.file).pipe(Effect.forkIn(layerScope))
            })
          const handle = yield* spawnServer({ bin: choice.bin, args: serverArgs(), env }, onLine)
          yield* Ref.set(server, Option.some(handle))
          const timedOut = yield* Ref.make(false)
          const latest = Effect.map(Ref.get(server), (c) => Option.isSome(c) && c.value === handle)

          yield* Effect.gen(function* () {
            const code = yield* Deferred.await(handle.exited)
            yield* Ref.set(step, null)
            const wasLatest = yield* latest
            if (wasLatest) yield* Ref.set(server, Option.none())
            yield* Console.error(`huntaway server exited (${code ?? "signal"})`)
            if (yield* Ref.get(stopping)) return
            if (yield* Deferred.isDone(handle.ready)) yield* serverLost
            else if ((yield* Ref.get(timedOut)) && wasLatest) yield* lateExit(choice.version)
          }).pipe(Effect.forkIn(layerScope))

          yield* Effect.gen(function* () {
            yield* Deferred.await(handle.ready)
            if ((yield* Ref.get(timedOut)) && (yield* latest) && !(yield* Ref.get(stopping))) {
              yield* lateReady
              yield* PubSub.publish(news, { _tag: "Up" })
            }
          }).pipe(Effect.forkIn(layerScope))

          const exitedEarly = Effect.gen(function* () {
            const [code, backup] = [yield* Deferred.await(handle.exited), yield* Ref.get(handle.backup)]
            const message =
              backup === null ? `Server exited with ${code === null ? "a signal" : `code ${code}`}` : `It couldn't back up the database: ${backup.why}`
            return yield* new StartFailed({ message, early: true, backup })
          })
          const quiet = Effect.gen(function* () {
            for (;;) {
              const left = (yield* Ref.get(heard)) + READY_TIMEOUT_MS - (yield* Clock.currentTimeMillis)
              if (left <= 0) break
              yield* Effect.sleep(left)
            }
            yield* Ref.set(timedOut, true)
            const doing = (yield* SubscriptionRef.get(startup)).step.toLowerCase()
            return yield* new StartFailed({
              message: `Server did not start: it said nothing for ${READY_TIMEOUT_MS / 1000}s while ${doing}`,
              early: false,
              backup: null,
            })
          })
          return yield* Effect.raceFirst(Effect.raceFirst(Deferred.await(handle.ready), exitedEarly), quiet)
        }).pipe(
          Effect.tapError((e) =>
            Effect.flatMap(Ref.get(stopping), (stop) =>
              choice.version !== null && e.early && !stop ? note(`huntaway ${choice.version} didn't start (${e.message})`) : Effect.void,
            ),
          ),
        )

      const startServer = Effect.gen(function* () {
        yield* SubscriptionRef.set(starting, true)
        yield* Effect.forkIn(loginPath, layerScope)
        yield* Effect.forkIn(releaseVars, layerScope)
        yield* SubscriptionRef.update(startup, (s) => ({ ...s, log: [] }))
        if (desktop.resourcesDir !== null) {
          const trying = (yield* readAppState(appDir))["trying"]
          if (typeof trying === "string" && !(yield* Ref.get(failed)).includes(trying)) {
            yield* note(`huntaway ${trying} didn't come up after an update`)
            yield* Ref.update(failed, (v) => [...v, trying])
          }
        }
        const started = yield* startWithFallback({
          choose: findServer,
          start: startOne,
          portTaken: checkPort(true),
          failed,
          saveBad,
          stopping: Ref.get(stopping),
        })
        return started.token ?? (yield* readToken)
      }).pipe(Effect.ensuring(SubscriptionRef.set(starting, false)))

      const lateExit = (version: string | null) =>
        Effect.gen(function* () {
          if (version === null || (yield* Ref.get(stopping)) || (yield* Ref.get(windows)) === 0) return
          yield* note(`huntaway ${version} exited before it was ready`)
          yield* Ref.update(failed, (v) => (v.includes(version) ? v : [...v, version]))
          yield* PubSub.publish(news, { _tag: "Up" })
        })

      const serverLost: Effect.Effect<void, never, Needs> = Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis
        const recent = (yield* Ref.get(restarts)).filter((t) => now - t < 5 * 60_000)
        if (recent.length >= 5) {
          yield* Ref.set(restarts, [])
          yield* PubSub.publish(news, {
            _tag: "Down",
            error: unavailable({ message: `It stopped ${recent.length + 1} times in five minutes.` }, "Huntaway's server stopped"),
          })
          return
        }
        yield* Ref.set(restarts, [...recent, now])
        yield* Effect.sleep(Math.min(30_000, 1000 * 2 ** recent.length))
        if ((yield* Ref.get(stopping)) || (yield* Ref.get(windows)) === 0) return
        const up = yield* healthy(base, desktop.port).pipe(
          Effect.flatMap((ok) => (ok ? Effect.succeed(true) : Effect.as(startServer, true))),
          Effect.catch((e) =>
            checkPort(false).pipe(
              Effect.tap((ok) =>
                ok
                  ? Effect.void
                  : PubSub.publish(news, {
                      _tag: "Down",
                      error: unavailable(
                        { message: `It didn't start again: ${e.message}`, backup: "backup" in e ? e.backup : null },
                        "Huntaway's server stopped",
                      ),
                    }),
              ),
            ),
          ),
        )
        if (up) yield* Console.log("the huntaway server is up again")
      })

      const resolveTarget = Effect.gen(function* () {
        if (desktop.file.serverUrl !== null) return { base: desktop.file.serverUrl.replace(/\/+$/, ""), token: desktop.file.token ?? "" }
        yield* setStep(appStep("Looking for the server", `on port ${desktop.port}`))
        if (yield* healthy(base, desktop.port)) return { base, token: yield* readToken }
        return yield* startServer.pipe(
          Effect.map((token) => ({ base, token })),
          Effect.catch((e) => checkPort(false).pipe(Effect.flatMap((ok) => (ok ? Effect.map(readToken, (token) => ({ base, token })) : Effect.fail(e))))),
        )
      }).pipe(Effect.mapError((e) => unavailable({ message: e.message, backup: e._tag === "StartFailed" ? e.backup : null })))

      const begin = SynchronizedRef.modifyEffect(resolving, (current) =>
        Option.isSome(current)
          ? Effect.succeed([current.value, current] as const)
          : Effect.gen(function* () {
              const deferred = yield* Deferred.make<Target, ServerUnavailable>()
              yield* resolveTarget.pipe(
                Effect.exit,
                Effect.flatMap((exit) => Deferred.done(deferred, exit)),
                Effect.ensuring(SynchronizedRef.set(resolving, Option.none())),
                Effect.forkIn(layerScope),
              )
              return [deferred, Option.some(deferred)] as const
            }),
      )

      const quit = (then: Effect.Effect<void>) =>
        Effect.gen(function* () {
          const current = yield* Ref.get(server)
          if (Option.isNone(current)) return false
          if (!(yield* Ref.getAndSet(stopping, true))) {
            yield* setStep(appStep("Stopping the server", "Agents keep running, and the next server picks them back up."))
            yield* current.value.stop.pipe(Effect.andThen(Ref.set(server, Option.none())), Effect.andThen(then), Effect.forkIn(layerScope))
          }
          return true
        })

      yield* Effect.addFinalizer(() =>
        Ref.set(stopping, true).pipe(
          Effect.andThen(Ref.getAndSet(server, Option.none())),
          Effect.flatMap((c) => (Option.isSome(c) ? c.value.stop : Effect.void)),
        ),
      )

      return Servers.of({
        resolve: Effect.gen(function* () {
          const kept = yield* Ref.getAndSet(early, Option.none())
          const found = yield* Deferred.await(Option.isSome(kept) ? kept.value : yield* begin)
          yield* Ref.set(target, Option.some(found))
          return found
        }).pipe(Effect.provideContext(context)),
        prestart: Ref.set(windows, 1).pipe(Effect.andThen(Effect.flatMap(begin, (d) => Ref.set(early, Option.some(d)))), Effect.provideContext(context)),
        starting,
        installKind: installKind.pipe(Effect.provideContext(context)),
        target: Ref.get(target),
        news,
        setWindows: (count) => Ref.set(windows, count),
        skipBackupOnce: note("starting without a backup of the database, as asked").pipe(Effect.andThen(Ref.set(skipBackup, true))),
        log: Effect.map(SubscriptionRef.get(startup), (s) => s.log),
        startup,
        setStep,
        runningNow: () => Option.isSome(Ref.getUnsafe(server)),
        quit: (then) => quit(then).pipe(Effect.provideContext(context)),
      })
    }),
  )
}
