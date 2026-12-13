import { Clock, Context, Effect, FiberSet, FileSystem, Layer, Option, Schedule, Schema } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import type { RunId } from "@huntaway/contracts"
import type { ProcessSpec } from "../agents/AgentDriver.ts"
import { expandHome } from "../agents/adapterSupport.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { RunDir } from "./RunDir.ts"

export const KILL_GRACE = "10 seconds"
export const ORPHAN_GRACE_MS = 10_000
export const REAP_WAIT_MS = 60_000
export const REAP_GRACE_MS = 10_000

export class ShimFailed extends Schema.TaggedError<ShimFailed, { readonly brand: unique symbol }>()("ShimFailed", {
  run: Schema.String,
  reason: Schema.String,
}) {}

const TARGET_DIR = decodeURIComponent(new URL("../../../../target/", import.meta.url).pathname)

type Signal = "SIGTERM" | "SIGKILL" | 0

const signal = (pid: number, sig: Signal) =>
  Effect.sync(() => {
    try {
      process.kill(pid, sig)
      return true
    } catch {
      return false
    }
  })

const alive = (pid: number) =>
  Effect.sync(() => {
    try {
      process.kill(pid, 0)
      return true
    } catch (e) {
      return e instanceof Error && "code" in e && e.code === "EPERM"
    }
  })

export class Shim extends Context.Service<Shim>()("huntaway-server/runs/Shim", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const dir = yield* RunDir
    const escalations = yield* FiberSet.make()

    const isFile = (path: string) =>
      fs.stat(path).pipe(
        Effect.map((info) =>
          info.type === "File"
            ? Option.some(
                Option.getOrElse(
                  Option.map(info.mtime, (d) => d.getTime()),
                  () => 0,
                ),
              )
            : Option.none<number>(),
        ),
        Effect.orElseSucceed(() => Option.none<number>()),
      )

    const binary = Effect.gen(function* () {
      if (config.shimBin !== null) return config.shimBin
      let found: { readonly path: string; readonly mtime: number } | null = null
      for (const profile of ["release", "debug"]) {
        const path = `${TARGET_DIR}${profile}/ia-shim`
        const mtime = yield* isFile(path)
        if (Option.isSome(mtime) && (found === null || mtime.value > found.mtime)) found = { path, mtime: mtime.value }
      }
      if (found !== null) return found.path
      return config.exe === null ? null : `${config.exe.slice(0, Math.max(0, config.exe.lastIndexOf("/")))}/ia-shim`
    })

    const closeInput = (run: RunId) => dir.closeInput(run).pipe(Effect.catch((e) => Effect.logError(`run=${run} closing the agent's input: ${e.reason}`)))

    const watchOrphan = Effect.fn("Shim.watchOrphan")(function* (run: RunId) {
      const { agent } = yield* dir.pids(run)
      if (agent !== null && !(yield* dir.rebooted(run))) {
        const since = yield* Clock.currentTimeMillis
        let sig: "SIGTERM" | "SIGKILL" = "SIGTERM"
        while (yield* alive(-agent)) {
          if (sig === "SIGTERM" || (yield* Clock.currentTimeMillis) - since >= ORPHAN_GRACE_MS) {
            yield* signal(-agent, sig)
            sig = "SIGKILL"
          }
          yield* Effect.sleep("100 millis")
        }
      }
      yield* dir.setMarker(run, "orphan", false).pipe(Effect.catch((e) => Effect.logWarning(`run=${run} unmarking an orphan: ${e.reason}`)))
    })

    const watchReap = Effect.fn("Shim.watchReap")(function* (run: RunId) {
      const since = yield* Clock.currentTimeMillis
      let stopping: number | null = null
      while ((yield* dir.exit(run)) === null) {
        const now = yield* Clock.currentTimeMillis
        const { agent } = yield* dir.pids(run)
        if (agent === null) {
          if (now - since >= REAP_WAIT_MS) break
        } else if (!(yield* alive(agent)) || (yield* dir.rebooted(run))) break
        else if (stopping === null) {
          yield* Effect.logWarning(`run=${run} stopping an agent that started after its launch was given up on`)
          yield* closeInput(run)
          yield* signal(-agent, "SIGTERM")
          stopping = now
        } else if (now - stopping >= REAP_GRACE_MS) yield* signal(-agent, "SIGKILL")
        yield* Effect.sleep(stopping !== null ? "100 millis" : "20 millis")
      }
      yield* dir.setMarker(run, "reap", false).pipe(Effect.catch((e) => Effect.logWarning(`run=${run} unmarking a reap: ${e.reason}`)))
    })

    return {
      binary,
      spawn: Effect.fn("Shim.spawn")(function* (run: RunId, spec: ProcessSpec) {
        const fail = (reason: string) => new ShimFailed({ run, reason })
        if ((yield* dir.pids(run)).agent !== null || (yield* dir.exit(run)) !== null) return yield* fail(`run ${run} was already started`)
        const shim = yield* binary
        if (shim === null || Option.isNone(yield* isFile(shim)))
          return yield* fail(`ia-shim not found (build it with \`cargo build --release -p ia-shim\` at the top of the checkout, or give --shim-bin)`)
        const cwd = expandHome(spec.cwd, config.home)
        if (
          !(yield* fs.stat(cwd).pipe(
            Effect.map((info) => info.type === "Directory"),
            Effect.orElseSucceed(() => false),
          ))
        )
          return yield* fail(`working directory ${cwd} does not exist`)
        const env: Record<string, string | undefined> = { ...config.agentEnv, ...Object.fromEntries(spec.env) }
        const code = yield* spawner
          .exitCode(
            ChildProcess.make(shim, [dir.path(run), "--", spec.program, ...spec.args], {
              cwd,
              env,
              extendEnv: true,
              detached: false,
              stdin: "ignore",
              stdout: "ignore",
              stderr: "ignore",
            }),
          )
          .pipe(Effect.mapError((e) => fail(`failed to launch ia-shim: ${e.message}`)))
        if (Number(code) !== 0) return yield* fail(`ia-shim exited with exit status: ${code}`)
        const started = Effect.gen(function* () {
          if ((yield* dir.pids(run)).agent !== null) return { started: true, error: null }
          const exit = yield* dir.exit(run)
          return exit !== null ? { started: false, error: exit.error ?? "the run exited immediately" } : { started: false, error: null }
        })
        const state = yield* started.pipe(Effect.repeat({ schedule: Schedule.spaced("50 millis"), until: (s) => s.started || s.error !== null, times: 99 }))
        if (state.error !== null) return yield* fail(state.error)
        return state.started ? undefined : yield* fail("the run did not start within 5s")
      }),
      kill: Effect.fn("Shim.kill")(function* (run: RunId) {
        if ((yield* dir.exit(run)) !== null || (yield* dir.rebooted(run))) return false
        const { agent } = yield* dir.pids(run)
        if (agent === null) return false
        yield* signal(-agent, "SIGTERM")
        yield* FiberSet.run(
          escalations,
          Effect.gen(function* () {
            yield* Effect.sleep(KILL_GRACE)
            if ((yield* dir.exit(run)) === null) yield* signal(-agent, "SIGKILL")
          }),
        )
        return true
      }),
      killAgentOnly: Effect.fn("Shim.killAgentOnly")(function* (run: RunId) {
        if ((yield* dir.exit(run)) !== null || (yield* dir.rebooted(run))) return false
        const { agent } = yield* dir.pids(run)
        return agent !== null && agent > 1 ? yield* signal(-agent, "SIGKILL") : false
      }),
      isAlive: alive,
      vanished: (run: RunId) =>
        Effect.gen(function* () {
          const { shim } = yield* dir.pids(run)
          return shim !== null && (!(yield* alive(shim)) || (yield* dir.rebooted(run))) && (yield* dir.exit(run)) === null
        }),
      stopOrphan: Effect.fn("Shim.stopOrphan")(function* (run: RunId) {
        const { agent } = yield* dir.pids(run)
        if (agent === null || !(yield* alive(agent)) || (yield* dir.rebooted(run))) return
        yield* Effect.logWarning(`run=${run} stopping an agent whose supervisor (ia-shim) disappeared`)
        yield* dir.setMarker(run, "orphan", true).pipe(Effect.catch((e) => Effect.logError(`run=${run} marking an agent to stop: ${e.reason}`)))
        yield* watchOrphan(run)
      }),
      watchOrphan,
      reap: Effect.fn("Shim.reap")(function* (run: RunId) {
        yield* closeInput(run)
        const specWritten = yield* fs.exists(`${dir.path(run)}/spec.json`).pipe(Effect.orElseSucceed(() => false))
        if (!specWritten || (yield* dir.exit(run)) !== null) return
        yield* dir.setMarker(run, "reap", true).pipe(Effect.catch((e) => Effect.logError(`run=${run} marking a run to stop: ${e.reason}`)))
        yield* FiberSet.run(escalations, watchReap(run))
      }),
      watchReap,
      resumeMarked: Effect.fn("Shim.resumeMarked")(function* (run: RunId) {
        if (yield* dir.marker(run, "orphan")) yield* FiberSet.run(escalations, watchOrphan(run))
        if (!(yield* dir.marker(run, "reap"))) return
        yield* closeInput(run)
        yield* FiberSet.run(escalations, watchReap(run))
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
