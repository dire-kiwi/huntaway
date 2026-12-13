import { Config, Deferred, Effect, FiberMap, Option, RcMap, Ref, Semaphore, Stream } from "effect"
import type { Scope } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { Desktop } from "./Desktop.ts"
import { serverPath } from "./install.ts"

export type ForwardAnswer = { readonly url: string } | { readonly error: string }

const START_TIMEOUT = "30 seconds"
export const WATCHDOG = `exec 3<&0 </dev/null; (read -r _ <&3; kill -KILL 0) & exec 3<&-; exec "$@"`
export const isTailcatAddress = (value: unknown): value is string => typeof value === "string" && /^tc[A-Za-z0-9_-]{8,1024}$/.test(value)
export const forwardedAt = (line: string): string | null => /^#?\s*forwarding (127\.0\.0\.1:\d+|\[::1\]:\d+) ->/.exec(line.trim())?.[1] ?? null
export const cantListen = (why: string): boolean => why.startsWith("listen on ")

const lastLine = (text: string) =>
  text
    .split("\n")
    .map((l) => l.replace(/^#\s*/, "").trim())
    .findLast(Boolean) ?? ""
const options = (PATH: string) => ({ detached: true, env: { PATH }, extendEnv: true, stdin: { stream: Stream.never } })
const isHostId = (value: unknown): value is string => typeof value === "string" && value !== "" && value.length <= 256

export const makeForwards: Effect.Effect<
  { readonly forward: (board: string, address: unknown, port: unknown, host?: unknown) => Effect.Effect<ForwardAnswer> },
  never,
  Desktop | ChildProcessSpawner.ChildProcessSpawner | Scope.Scope
> = Effect.gen(function* () {
  const [desktop, spawner] = yield* Effect.all([Desktop, ChildProcessSpawner.ChildProcessSpawner], { concurrency: 1 })
  const given = yield* Config.String("HUNTAWAY_TAILCAT").pipe(Config.option, Effect.orElseSucceed(Option.none))
  const bin = Option.getOrElse(Option.filter(given, Boolean), () => "tailcat")
  const path = yield* Effect.cached(Effect.provideService(serverPath(desktop), ChildProcessSpawner.ChildProcessSpawner, spawner))
  const urls = yield* Ref.make<ReadonlyMap<string, { readonly address: string; readonly url: string }>>(new Map())
  const running = yield* FiberMap.make<string>()
  const locks = yield* RcMap.make({ lookup: () => Semaphore.make(1) })
  const notInstalled = `tailcat isn't installed on this computer (looked for ${bin}): see https://tailscale.com/tailcat`

  const attempt = (key: string, address: string, port: number, local: number, ready: (answer: ForwardAnswer) => Effect.Effect<void>) =>
    Effect.scoped(
      Effect.gen(function* () {
        const PATH = yield* path
        const args = ["forward", address, `${local}:${port}`]
        const command =
          desktop.platform === "win32"
            ? ChildProcess.make(bin, args, options(PATH))
            : ChildProcess.make("bash", ["-c", WATCHDOG, "huntaway-tailcat", bin, ...args], options(PATH))
        const child = yield* spawner.spawn(command)
        const stderr = yield* Ref.make("")
        const at = yield* child.stderr.pipe(
          Stream.decodeText(),
          Stream.tap((text) => Ref.update(stderr, (s) => (s + text).slice(-2000))),
          Stream.splitLines,
          Stream.map(forwardedAt),
          Stream.filter((a) => a !== null),
          Stream.runHead,
          Effect.orElseSucceed(() => Option.none<string>()),
        )
        if (Option.isNone(at)) {
          const code = yield* child.exitCode.pipe(
            Effect.map(Number),
            Effect.orElseSucceed(() => null),
          )
          if (code === 127) return yield* Effect.as(ready({ error: notInstalled }), false)
          const why = lastLine(yield* Ref.get(stderr))
          if (local !== 0 && cantListen(why)) return true
          return yield* Effect.as(ready({ error: why === "" ? "tailcat stopped before it forwarded the port" : `tailcat: ${why}` }), false)
        }
        const url = `http://${at.value}/`
        yield* Ref.update(urls, (m) => new Map([...m, [key, { address, url }]]))
        yield* ready({ url })
        yield* Effect.ignore(child.exitCode)
        return false
      }),
    )

  const run = (key: string, address: string, port: number, ready: (answer: ForwardAnswer) => Effect.Effect<void>) =>
    attempt(key, address, port, port, ready).pipe(
      Effect.flatMap((taken) => (taken ? attempt(key, address, port, 0, ready) : Effect.succeed(false))),
      Effect.catch((e) => ready({ error: e.reason._tag === "NotFound" ? notInstalled : e.message })),
      Effect.ensuring(Ref.update(urls, (m) => new Map([...m].filter(([k, v]) => k !== key || v.address !== address)))),
    )

  const forward = (board: string, address: unknown, port: unknown, host?: unknown): Effect.Effect<ForwardAnswer> =>
    Effect.gen(function* () {
      if (!isTailcatAddress(address)) return { error: "That isn't a tailcat address." }
      if (typeof port !== "number" || !Number.isInteger(port) || port <= 0 || port > 65535) return { error: "That isn't a port." }
      if (host !== undefined && !isHostId(host)) return { error: "That isn't a host." }
      const key = host === undefined ? `${address}:${port}` : `${port} ${board} ${host}`
      return yield* Effect.scoped(
        Effect.flatMap(RcMap.get(locks, key), (s) =>
          Semaphore.withPermits(
            s,
            1,
          )(
            Effect.gen(function* () {
              const have = (yield* Ref.get(urls)).get(key)
              if (have?.address === address) return { url: have.url }
              yield* FiberMap.remove(running, key)
              const ready = yield* Deferred.make<ForwardAnswer>()
              yield* FiberMap.run(
                running,
                key,
                run(key, address, port, (a) => Effect.asVoid(Deferred.succeed(ready, a))),
              )
              return yield* Deferred.await(ready).pipe(
                Effect.timeoutOrElse({
                  duration: START_TIMEOUT,
                  orElse: () => Effect.as(FiberMap.remove(running, key), { error: "tailcat didn't forward the port in time" }),
                }),
              )
            }),
          ),
        ),
      )
    })

  return { forward }
})
