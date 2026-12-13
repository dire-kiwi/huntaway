import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Queue, Stream } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { ensureShim, fakeAgent, fakeTask, whileTicking } from "@huntaway/testing"
import { RunId } from "@huntaway/contracts"
import type { LaunchSpec } from "../agents/AgentDriver.ts"
import { Changes } from "../platform/Changes.ts"
import { SERVE_ENV } from "../platform/ServerConfig.ts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { RunDir } from "./RunDir.ts"
import { RunFollower, SHIM_VANISHED } from "./RunFollower.ts"
import { RunRepo } from "./RunRepo.ts"
import { Shim } from "./Shim.ts"
import type { ShimFailed } from "./Shim.ts"
import { AT, linesLive, linesTest, runExited, withOutputLines } from "./tests/helpers.ts"
import type { Gen, RunsEnv } from "./tests/helpers.ts"

const SHIM = ensureShim()
const shimLive = <A>(name: string, body: (lines: Queue.Queue<string>) => Gen<RunsEnv, A>, config: Partial<ServerConfigShape> = {}) =>
  linesLive(name, body, { shimBin: SHIM, ...config })
const shimTest = <A>(name: string, body: (lines: Queue.Queue<string>) => Gen<RunsEnv, A>, config: Partial<ServerConfigShape> = {}) =>
  linesTest(name, body, { shimBin: SHIM, ...config })

const prepared = (spec: Partial<LaunchSpec> & Pick<LaunchSpec, "program">) =>
  Effect.gen(function* () {
    const [repo, dir, fs, task] = [yield* RunRepo, yield* RunDir, yield* FileSystem.FileSystem, yield* fakeTask]
    const cwd = yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-run-" })
    const run = yield* repo.insert({ id: RunId.make(`run-${task}`), task_id: task, kind: "prompt", created_at: AT })
    const full: LaunchSpec = {
      args: [],
      env: [],
      cwd,
      configDir: null,
      prompt: "",
      input: false,
      promptId: null,
      systemPrompt: null,
      mcpServers: null,
      mcpRun: null,
      ...spec,
    }
    yield* dir.prepare(run.id, full)
    return { run, spec: full }
  })

const exited = Effect.flatMap(Changes, (c) => c.take)
const failure = <A, R>(effect: Effect.Effect<A, ShimFailed, R>) =>
  effect.pipe(
    Effect.flip,
    Effect.map((e) => e.reason),
  )
const agentProcess = (script: string) =>
  Effect.gen(function* () {
    const handle = yield* (yield* ChildProcessSpawner.ChildProcessSpawner).spawn(
      ChildProcess.make("sh", ["-c", script], { detached: true, stdin: "ignore", stderr: "ignore" }),
    )
    yield* handle.stdout.pipe(
      Stream.decodeText(),
      Stream.splitLines,
      Stream.filter((l) => l === "ready"),
      Stream.take(1),
      Stream.runDrain,
    )
    return handle
  }).pipe(Effect.orDie)

const setEnv = (set: Readonly<Record<string, string>>) => {
  const before = Object.fromEntries(Object.keys(set).map((k) => [k, process.env[k]]))
  Object.assign(process.env, set)
  return () => {
    for (const [k, v] of Object.entries(before)) {
      if (v === undefined) delete process.env[k]
      else process.env[k] = v
    }
  }
}

describe.skipIf(SHIM === null)("Shim (needs cargo to build ia-shim)", () => {
  shimLive("relays the prompt and then the input to the agent, and records how it exited", function* (lines) {
    const [shim, dir, follower] = [yield* Shim, yield* RunDir, yield* RunFollower]
    const { run, spec } = yield* prepared({ program: "cat", prompt: "hello\n", input: true })
    yield* shim.spawn(run.id, spec)
    const pids = yield* dir.pids(run.id)
    assert.isTrue(pids.agent !== null && pids.shim !== null)
    yield* follower.follow(run)
    assert.strictEqual(yield* Queue.take(lines), "hello")
    assert.isTrue(yield* dir.appendInput(run.id, '{"type":"user"}'))
    assert.strictEqual(yield* Queue.take(lines), '{"type":"user"}')
    yield* dir.closeInput(run.id)
    assert.deepStrictEqual(runExited(yield* exited).exit, { code: 0, signal: null })
    assert.include(yield* failure(shim.spawn(run.id, spec)), "was already started")
  })

  shimLive("fails a launch the shim could not start, or that has nowhere to run", function* () {
    const shim = yield* Shim
    for (const [spec, expected] of [
      [{ program: "/nonexistent/claude" }, "failed to start /nonexistent/claude"],
      [{ program: "true", cwd: "/nonexistent/folder" }, "working directory /nonexistent/folder does not exist"],
    ] as const) {
      const p = yield* prepared(spec)
      assert.include(yield* failure(shim.spawn(p.run.id, p.spec)), expected)
    }
  })

  shimLive(
    "says where to get ia-shim when there is none",
    function* () {
      const { run, spec } = yield* prepared({ program: "true" })
      assert.include(yield* failure((yield* Shim).spawn(run.id, spec)), "ia-shim not found")
    },
    { shimBin: "/nonexistent/ia-shim" },
  )

  it.live("an agent's run doesn't get the server's own settings", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const stand = `${yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-shim-" })}/shim`
      yield* fs.writeFileString(stand, `#!/bin/sh\nenv > "$1/env.txt"\necho $$ > "$1/pid"\n`, { mode: 0o755 })
      yield* Effect.acquireRelease(
        Effect.sync(() =>
          setEnv({ HA185_KEPT: "yes", HUNTAWAY_CLAUDE_BIN: "/bin/true", ...Object.fromEntries(SERVE_ENV.map((k) => [k, `from-the-server-${k}`])) }),
        ),
        (restore) => Effect.sync(restore),
      )
      const env = yield* withOutputLines(
        () =>
          Effect.gen(function* () {
            const { run, spec } = yield* prepared({ program: "true", env: [["HUNTAWAY_FROM_LAUNCH", "1"]] })
            yield* (yield* Shim).spawn(run.id, spec)
            return yield* fs.readFileString(`${(yield* RunDir).path(run.id)}/env.txt`)
          }),
        { shimBin: stand },
      )
      const vars = new Map(
        env
          .split("\n")
          .filter(Boolean)
          .map((l) => [l.slice(0, l.indexOf("=")), l.slice(l.indexOf("=") + 1)]),
      )
      for (const k of SERVE_ENV) assert.isUndefined(vars.get(k), `${k} reached the agent`)
      assert.deepStrictEqual([vars.get("HA185_KEPT"), vars.get("HUNTAWAY_CLAUDE_BIN"), vars.get("HUNTAWAY_FROM_LAUNCH")], ["yes", "/bin/true", "1"])
      assert.isTrue((vars.get("PATH") ?? "") !== "")
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  shimLive("stops a run's agent with SIGTERM to its process group", function* () {
    const [shim, follower] = [yield* Shim, yield* RunFollower]
    const { run, spec } = yield* prepared({ program: "sleep", args: ["30"] })
    yield* shim.spawn(run.id, spec)
    yield* follower.follow(run)
    assert.isTrue(yield* shim.kill(run.id))
    assert.deepStrictEqual([runExited(yield* exited).exit, yield* shim.kill(run.id)], [{ code: null, signal: 15 }, false])
  })

  shimLive("a run from before a reboot isn't signalled", function* () {
    const [shim, fs, other, agent] = [yield* Shim, yield* FileSystem.FileSystem, yield* agentProcess("echo ready; exec sleep 30"), yield* fakeAgent()]
    yield* fs.writeFileString(`${agent.dir}/pid`, String(other.pid))
    yield* fs.writeFileString(`${agent.dir}/run.json`, '{"boot":"a boot before this one","format":6}')
    assert.deepStrictEqual([yield* shim.kill(agent.run.id), yield* shim.isAlive(other.pid)], [false, true])
  })

  shimTest("an agent that outlives its shim is stopped", function* () {
    const [follower, fs, orphan, agent] = [
      yield* RunFollower,
      yield* FileSystem.FileSystem,
      yield* agentProcess("echo ready; exec sleep 60"),
      yield* fakeAgent(),
    ]
    yield* fs.writeFileString(`${agent.dir}/pid`, String(orphan.pid))
    yield* agent.shimGone
    yield* follower.follow(agent.run)
    assert.deepStrictEqual(runExited(yield* whileTicking(exited)).exit, { code: null, signal: null, error: SHIM_VANISHED })
    yield* whileTicking(orphan.exitCode.pipe(Effect.ignore))
  })

  shimTest("an orphan that ignores SIGTERM is killed after its grace", function* () {
    const [shim, dir, fs, orphan, agent] = [
      yield* Shim,
      yield* RunDir,
      yield* FileSystem.FileSystem,
      yield* agentProcess("trap '' TERM; echo ready; exec sleep 60"),
      yield* fakeAgent(),
    ]
    yield* fs.writeFileString(`${agent.dir}/pid`, String(orphan.pid))
    yield* whileTicking(shim.stopOrphan(agent.run.id), "1 second")
    assert.deepStrictEqual([yield* dir.marker(agent.run.id, "orphan"), yield* shim.isAlive(-Number(orphan.pid))], [false, false])
  })

  shimTest("an agent the shim starts after its launch was given up on is stopped", function* () {
    const [shim, dir, fs, agent] = [yield* Shim, yield* RunDir, yield* FileSystem.FileSystem, yield* fakeAgent()]
    yield* fs.writeFileString(`${agent.dir}/spec.json`, "{}")
    yield* shim.reap(agent.run.id)
    assert.isTrue(yield* agent.inputClosed, "an agent that reads its input as it works isn't left waiting for more")
    assert.isTrue(yield* dir.marker(agent.run.id, "reap"))
    const late = yield* agentProcess("echo ready; exec sleep 60")
    yield* fs.writeFileString(`${agent.dir}/pid`, String(late.pid))
    yield* whileTicking(late.exitCode.pipe(Effect.ignore), "100 millis")
  })

  shimTest("a late agent that ignores SIGTERM is killed after REAP_GRACE; one that never starts is given up after REAP_WAIT", function* () {
    const [shim, dir, fs, agent] = [yield* Shim, yield* RunDir, yield* FileSystem.FileSystem, yield* fakeAgent()]
    yield* fs.writeFileString(`${agent.dir}/spec.json`, "{}")
    const late = yield* agentProcess("trap '' TERM; echo ready; exec sleep 60")
    yield* fs.writeFileString(`${agent.dir}/pid`, String(late.pid))
    yield* whileTicking(shim.watchReap(agent.run.id), "1 second")
    assert.deepStrictEqual([yield* shim.isAlive(-Number(late.pid)), yield* dir.marker(agent.run.id, "reap")], [false, false])
    const never = yield* fakeAgent()
    yield* shim.reap(never.run.id)
    assert.isFalse(yield* dir.marker(never.run.id, "reap"))
    const slow = yield* fakeAgent()
    yield* fs.writeFileString(`${slow.dir}/spec.json`, "{}")
    yield* whileTicking(shim.watchReap(slow.run.id), "10 seconds")
  })
})
