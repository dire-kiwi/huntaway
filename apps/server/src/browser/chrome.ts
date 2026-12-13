import { Effect, Fiber, Queue, Stream } from "effect"
import type { Cause, Scope } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { chromeProxyArgs } from "../platform/socks.ts"
import { makeCdp } from "./cdp.ts"
import type { Cdp } from "./cdp.ts"

export type ChromeLaunch = { readonly executable: string; readonly profileDir: string; readonly sandbox: boolean; readonly proxy: string | null }
export type ChromeProcess = { readonly cdp: Cdp; readonly stderr: Effect.Effect<string> }

const BASE_ARGS = (
  "--headless --remote-debugging-pipe --no-first-run --no-default-browser-check --disable-background-networking " +
  "--disable-features=Translate,MediaRouter,OptimizationHints --disable-gpu --disable-renderer-backgrounding " +
  "--disable-background-timer-throttling --disable-backgrounding-occluded-windows --hide-scrollbars --mute-audio " +
  "--password-store=basic --use-mock-keychain"
).split(" ")

export const chromeArgs = (l: ChromeLaunch): ReadonlyArray<string> => [
  ...BASE_ARGS,
  `--user-data-dir=${l.profileDir}`,
  ...(l.sandbox ? [] : ["--no-sandbox"]),
  ...chromeProxyArgs(l.proxy),
  "about:blank",
]

const encoder = new TextEncoder()

export const lastSaid = (stderr: string) => {
  const lines = stderr
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l !== "" && !/:ERROR:dbus\//u.test(l))
  const last = lines.slice(-3)
  const crash = lines.findLast((l) => /Received signal|Check failed|FATAL:/u.test(l))
  return (crash === undefined || last.includes(crash) ? last : [crash, ...last]).join(" / ")
}

export const splitMessages = <E, R>(text: Stream.Stream<string, E, R>): Stream.Stream<string, E, R> =>
  text.pipe(
    Stream.mapAccum(
      () => "",
      (rest, chunk) => {
        const parts = (rest + chunk).split("\0")
        return [parts.pop() ?? "", parts] as const
      },
    ),
  )

export const startChrome = Effect.fnUntraced(function* (
  launch: ChromeLaunch,
): Effect.fn.Return<ChromeProcess, never, Scope.Scope | ChildProcessSpawner.ChildProcessSpawner> {
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
  const writes = yield* Queue.unbounded<Uint8Array, Cause.Done>()
  let errText = ""
  let fatal: string | null = null
  const spawned = yield* spawner
    .spawn(
      ChildProcess.make(launch.executable, [...chromeArgs(launch)], {
        extendEnv: true,
        detached: false,
        killSignal: "SIGKILL",
        stdin: "ignore",
        stdout: "ignore",
        stderr: "pipe",
        additionalFds: { fd3: { type: "input", stream: Stream.fromQueue(writes) }, fd4: { type: "output" } },
      }),
    )
    .pipe(Effect.result)

  if (spawned._tag === "Failure") {
    const why = `Chrome couldn't start (${spawned.failure.message})`
    return { cdp: yield* makeCdp(() => Effect.void, Stream.empty, Effect.succeed(why)), stderr: Effect.succeed(why) }
  }
  const handle = spawned.success
  const errors = yield* handle.stderr.pipe(
    Stream.decodeText(),
    Stream.runForEach((chunk) =>
      Effect.sync(() => {
        const before = errText
        errText = (errText + chunk).slice(-4000)
        if (fatal !== null) return
        const found = `${before.slice(before.lastIndexOf("\n") + 1)}${chunk}`.split("\n").find((l) => /:FATAL:|Check failed/u.test(l))
        if (found !== undefined) fatal = found.trim().slice(0, 1000)
      }),
    ),
    Effect.ignore,
    Effect.forkScoped,
  )
  const exited = handle.exitCode.pipe(
    Effect.map((code) => ({ why: `Chrome exited (${Number(code)})`, ok: Number(code) === 0 })),
    Effect.orElseSucceed(() => ({ why: "Chrome stopped", ok: false })),
    Effect.flatMap(({ why, ok }) =>
      Effect.andThen(
        Fiber.await(errors),
        Effect.gen(function* () {
          if (!ok) yield* Effect.logWarning(`${why}; what it wrote last:\n${errText}`)
          const last = lastSaid(errText)
          const said = fatal === null || last.includes(fatal) ? last : `${fatal} / ${last}`
          return `${why}${said === "" ? "" : `: ${said}`}`
        }),
      ),
    ),
  )
  const cdp = yield* makeCdp(
    (message) => Effect.asVoid(Queue.offer(writes, encoder.encode(`${message}\0`))),
    splitMessages(handle.getOutputFd(4).pipe(Stream.decodeText())),
    exited,
  )
  yield* Effect.addFinalizer(() =>
    Effect.gen(function* () {
      if ((yield* cdp.status) === null) yield* cdp.send("Browser.close", {}, undefined, "2 seconds").pipe(Effect.ignore)
      yield* Queue.end(writes)
      yield* cdp.closed.pipe(Effect.timeoutOption("3 seconds"))
    }),
  )
  return { cdp, stderr: Effect.sync(() => errText) }
})
