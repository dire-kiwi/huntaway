import { assert, describe, it } from "@effect/vitest"
import { spawn } from "node:child_process"
import { Deferred, Effect, Exit, FileSystem, Layer } from "effect"
import type { Scope } from "effect"
import { TestClock } from "effect/testing"
import { fakeAgent, fakeTask, TestRuns } from "@huntaway/testing"
import { Timestamp } from "@huntaway/contracts"
import type { TaskId, TaskServer } from "@huntaway/contracts"
import { Leftovers } from "../tasks/Leftovers.ts"
import type { LeftoverProc } from "../tasks/Leftovers.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { leftRunning, parseStat, parseTcp, sharedSince, shellsServe, shown, TASK_ENV, taskOf } from "./devServers/proc.ts"
import { DevServers, SUPPORTED } from "./DevServers.ts"
import type { Gen } from "./tests/helpers.ts"

const listed = (port: number, pid: number, since: string, address = "127.0.0.1"): TaskServer => ({
  port,
  address,
  pid,
  pgid: pid,
  command: "x",
  since: Timestamp.make(since),
  detached: true,
})
const proc = (pid: number, ppid: number, argv: ReadonlyArray<string>): LeftoverProc => ({
  pid,
  ppid,
  pgid: pid,
  uid: 1000,
  start: "1",
  argv,
  cmd: argv.join(" "),
  exe: null,
})
const tcpLine = (i: number, local: string, rem: string, st: string, inode: number) =>
  `   ${i}: ${local} ${rem} ${st} 00000000:00000000 00:00000000 00000000  1000        0 ${inode} 1`
const byPort = ([a]: readonly [number, string], [b]: readonly [number, string]) => a - b

describe("DevServers' /proc readers", () => {
  it("reads listening sockets from /proc/net/tcp", () => {
    const tcp = [
      "  sl local_address rem_address st tx_queue rx_queue tr tm->when retrnsmt uid timeout inode",
      tcpLine(0, "0100007F:10EB", "00000000:0000", "0A", 4242),
      tcpLine(1, "00000000:1F90", "00000000:0000", "0A", 4243),
      tcpLine(2, "0100007F:10EB", "0100007F:C350", "01", 4244),
    ].join("\n")
    assert.deepStrictEqual(parseTcp(tcp), [
      { inode: "4242", address: "127.0.0.1", port: 4331 },
      { inode: "4243", address: "0.0.0.0", port: 8080 },
    ])
    const z = "00000000000000000000000000000000:0000"
    const tcp6 = [
      "  sl local_address remote_address st tx_queue rx_queue tr tm->when retrnsmt uid timeout inode",
      tcpLine(0, "00000000000000000000000000000000:1F90", z, "0A", 5001),
      tcpLine(1, "00000000000000000000000001000000:0BB8", z, "0A", 5002),
      tcpLine(2, "0000000000000000FFFF00000100007F:0BB9", z, "0A", 5003),
    ].join("\n")
    assert.deepStrictEqual(
      parseTcp(tcp6).map((l) => [l.address, l.port]),
      [
        ["::", 8080],
        ["::1", 3000],
        ["127.0.0.1", 3001],
      ],
    )
  })

  it("reads the task from a process's environment", () => {
    assert.deepStrictEqual([taskOf("PATH=/bin\0HUNTAWAY_TASK_ID=t1\0HOME=/h\0"), taskOf("PATH=/bin\0HUNTAWAY_TASK_ID_X=t1\0"), taskOf("")], ["t1", null, null])
  })

  it("tells whether each of an agent's background shells, a session of its own, has a process listening (HA-409)", () => {
    assert.deepStrictEqual(parseStat("42 (node (x) y) S 7 42 40 0 -1"), { ppid: 7, pgid: 42, sid: 40 })
    const procs = [
      { pid: 101, ppid: 100, sid: 100, sockets: [] },
      { pid: 200, ppid: 100, sid: 200, sockets: [] },
      { pid: 201, ppid: 200, sid: 200, sockets: ["9", "10"] },
    ]
    assert.deepStrictEqual(
      [
        shellsServe(procs, new Set(["10"]), 100),
        shellsServe(procs, new Set(["11"]), 100),
        shellsServe([...procs, { pid: 300, ppid: 100, sid: 300, sockets: ["9"] }], new Set(["10"]), 100),
        shellsServe(procs.slice(0, 1), new Set(["10"]), 100),
      ],
      [true, false, false, false],
    )
  })

  it("stops only what a task's agents left running: never the board, a board's server or a shim, nor what is under them", () => {
    const procs = [
      proc(10, 1, ["systemd", "--user"]),
      proc(20, 10, ["node", "main.ts", "serve"]),
      proc(21, 20, ["git", "status"]),
      proc(30, 10, ["/opt/huntaway", "serve", "--data-dir", "/d"]),
      proc(40, 1, ["/x/ia-shim", "/d/runs/r", "--", "claude"]),
      proc(41, 40, ["claude"]),
      proc(42, 41, ["bash", "-c", "pnpm dev"]),
      proc(50, 1, ["node", "vite"]),
      proc(60, 1, ["node", "vite"]),
    ]
    const named = new Map(procs.map((p) => [p.pid, p.pid === 60 ? "other" : "t"] as const))
    assert.deepStrictEqual(
      leftRunning(procs, named, "t", 20, new Set()).map((p) => p.pid),
      [50],
    )
    assert.deepStrictEqual(leftRunning(procs, named, "t", 20, new Set([50])), [])
  })

  it("keeps when a server was first seen, one per port, and says when nothing changed", () => {
    const before = [listed(3000, 1, "a")]
    assert.strictEqual(shown(before, [listed(3000, 1, "b")]), null)
    assert.deepStrictEqual(shown(before, [listed(4000, 2, "b"), listed(3000, 1, "b"), listed(3000, 1, "b", "::")]), [
      listed(3000, 1, "a"),
      listed(4000, 2, "b"),
    ])
    assert.deepStrictEqual(shown(before, []), [])
    assert.deepStrictEqual(shown([], [listed(3000, 1, "a", "192.168.1.5"), listed(3000, 2, "a", "0.0.0.0")]), [listed(3000, 2, "a", "0.0.0.0")])
    assert.deepStrictEqual(shown([], [listed(3000, 1, "a", "192.168.1.5")]), [listed(3000, 1, "a", "192.168.1.5")])
  })

  it("keeps that a port is shared with tailcat, by port", () => {
    const forwarded = Timestamp.make("2026-11-23T01:00:00.000Z")
    const before = [sharedSince(listed(3000, 1, "a"), forwarded)]
    assert.strictEqual(shown(before, [listed(3000, 1, "b")]), null)
    assert.deepStrictEqual(shown(before, [listed(3000, 2, "b"), listed(4000, 3, "b")]), [sharedSince(listed(3000, 2, "b"), forwarded), listed(4000, 3, "b")])
  })
})

const TestLive = DevServers.layer.pipe(Layer.provideMerge(Layer.mergeAll(TaskRepo.layer, Leftovers.layer)), Layer.provideMerge(TestRuns()))

const spawnNode = (task: TaskId, script: string, detached: boolean, killGroup: boolean, onOut: (out: string) => void, onExit: () => void) =>
  Effect.acquireRelease(
    Effect.sync(() => {
      const p = spawn(process.execPath, ["-e", script], { detached, stdio: ["ignore", "pipe", "ignore"], env: { ...process.env, [TASK_ENV]: task } })
      let out = ""
      p.stdout.on("data", (d: Buffer) => onOut((out += d.toString())))
      p.on("exit", onExit)
      return p
    }),
    (p) =>
      Effect.sync(() => {
        if (p.pid === undefined || (!killGroup && (p.exitCode !== null || p.signalCode !== null))) return
        try {
          process.kill(killGroup ? -p.pid : p.pid, "SIGKILL")
        } catch {}
      }),
  )

const server = (task: TaskId, detached: boolean, hosts: ReadonlyArray<string> = ["127.0.0.1"]) =>
  Effect.gen(function* () {
    const [port, exited] = [yield* Deferred.make<number, string>(), yield* Deferred.make<void>()]
    const script = `/* dev-server */ const net = require('node:net'); const hosts = [${hosts.map((h) => `'${h}'`).join(", ")}];
const next = (i, port) => i === hosts.length ? console.log('port ' + port) : net.createServer().listen(port, hosts[i], function () { next(i + 1, this.address().port) });
next(0, 0)`
    const child = yield* spawnNode(
      task,
      script,
      detached,
      false,
      (out) => {
        const m = /port (\d+)/.exec(out)
        if (m !== null) Deferred.doneUnsafe(port, Exit.succeed(Number(m[1])))
      },
      () => {
        Deferred.doneUnsafe(port, Exit.fail("the server exited"))
        Deferred.doneUnsafe(exited, Exit.void)
      },
    )
    return { pid: child.pid ?? 0, port: yield* Deferred.await(port), exited: Deferred.await(exited) }
  })

const acpAgent = (task: TaskId) =>
  Effect.gen(function* () {
    const [ports, serverGone] = [yield* Deferred.make<{ readonly agent: number; readonly server: number }, string>(), yield* Deferred.make<void, string>()]
    const listen = "require('node:net').createServer().listen(0, '127.0.0.1', function () { console.log(this.address().port) })"
    const script = `require('node:net').createServer().listen(0, '127.0.0.1', function () {
  const dev = require('node:child_process').spawn(process.execPath, ['-e', "${listen}"], { stdio: ['ignore', 'pipe', 'ignore'] })
  dev.stdout.on('data', (d) => console.log('ports ' + this.address().port + ' ' + String(d).trim() + ';'))
  dev.on('exit', () => console.log('server gone'))
})`
    yield* spawnNode(
      task,
      script,
      true,
      true,
      (out) => {
        const m = /ports (\d+) (\d+);/.exec(out)
        if (m !== null) Deferred.doneUnsafe(ports, Exit.succeed({ agent: Number(m[1]), server: Number(m[2]) }))
        if (out.includes("server gone")) Deferred.doneUnsafe(serverGone, Exit.void)
      },
      () => {
        Deferred.doneUnsafe(ports, Exit.fail("the agent exited"))
        Deferred.doneUnsafe(serverGone, Exit.fail("the agent exited"))
      },
    )
    return { ports: yield* Deferred.await(ports), serverGone: Deferred.await(serverGone) }
  })

const servers = (task: TaskId) => Effect.flatMap(TaskRepo, (repo) => repo.get(task)).pipe(Effect.map((t) => t?.servers ?? []))
const test = <A>(name: string, body: () => Gen<Scope.Scope | Layer.Success<typeof TestLive>, A>) =>
  it.effect.skipIf(!SUPPORTED)(name, () => Effect.gen(body).pipe(Effect.scoped, Effect.provide(TestLive)), 20_000)

describe("DevServers", () => {
  test("finds a task's server and stops it", function* () {
    const [dev, task, other] = [yield* DevServers, yield* fakeTask, yield* fakeTask]
    const s = yield* server(task, true)
    yield* dev.scan
    assert.deepStrictEqual(yield* servers(task), [])
    yield* dev.notifyRunEnded(task)
    yield* dev.scan
    const [found] = yield* servers(task)
    assert.isDefined(found)
    assert.deepStrictEqual([found?.port, found?.address, found?.pid, found?.pgid, found?.detached], [s.port, "127.0.0.1", s.pid, s.pid, true])
    assert.isTrue(found?.command.includes("dev-server"), found?.command)
    assert.deepStrictEqual(yield* servers(other), [])
    yield* TestClock.adjust("1 second")
    yield* dev.scan
    assert.strictEqual((yield* servers(task))[0]?.since, found?.since)
    const theirs = yield* Effect.flip(dev.stop(other, s.port))
    assert.deepStrictEqual([theirs._tag, theirs._tag === "NotFound" ? theirs.what : ""], ["NotFound", "server"])
    assert.strictEqual((yield* Effect.flip(dev.stop(task, 0)))._tag, "Invalid")
    yield* dev.stop(task, s.port)
    yield* s.exited
    yield* dev.scan
    assert.deepStrictEqual(yield* servers(task), [])
    yield* TestClock.adjust("5 minutes")
    const again = yield* server(task, true)
    yield* dev.scan
    assert.deepStrictEqual(yield* servers(task), [])
    assert.isAbove(again.port, 0)
  })

  test("a server its live run started is listed as the run's, and stopping it leaves the agent's process group alone", function* () {
    const [dev, fs, agent] = [yield* DevServers, yield* FileSystem.FileSystem, yield* fakeAgent()]
    yield* fs.writeFileString(`${agent.dir}/pid`, String(process.pid))
    const task = agent.run.task_id
    const s = yield* server(task, false)
    yield* dev.scan
    const [found] = yield* servers(task)
    assert.deepStrictEqual([found?.port, found?.pid, found?.detached], [s.port, s.pid, false])
    yield* dev.stop(task, s.port)
    yield* s.exited
    yield* dev.scan
    assert.deepStrictEqual(yield* servers(task), [])
  })

  test("an ACP run's agent, its adapter's child, isn't listed for its own ports; a server it started is, and stopping that leaves the agent (HE-149)", function* () {
    const [dev, fs, run] = [yield* DevServers, yield* FileSystem.FileSystem, yield* fakeAgent()]
    yield* fs.writeFileString(`${run.dir}/pid`, String(process.pid))
    yield* fs.writeFileString(`${run.dir}/acp.json`, "{}")
    const task = run.run.task_id
    const { ports, serverGone } = yield* acpAgent(task)
    yield* dev.scan
    assert.deepStrictEqual(
      (yield* servers(task)).map((s) => [s.port, s.detached]),
      [[ports.server, false]],
    )
    assert.strictEqual((yield* Effect.flip(dev.stop(task, ports.agent)))._tag, "NotFound")
    yield* dev.stop(task, ports.server)
    yield* serverGone
    yield* dev.scan
    assert.deepStrictEqual(yield* servers(task), [])
  })

  test("a server that stopped by itself is not stopped again, and goes from the list", function* () {
    const [dev, task] = [yield* DevServers, yield* fakeTask]
    const s = yield* server(task, true)
    yield* dev.notifyRunEnded(task)
    yield* dev.scan
    assert.strictEqual((yield* servers(task)).length, 1)
    process.kill(s.pid, "SIGKILL")
    yield* s.exited
    const gone = yield* Effect.flip(dev.stop(task, s.port))
    assert.deepStrictEqual([gone._tag, gone._tag === "Conflict" ? gone.detail : ""], ["Conflict", "that server isn't running any more"])
    assert.deepStrictEqual(yield* servers(task), [])
  })

  test("lists a server on another address and on localhost as on localhost, and one only on another address as on that (HE-85)", function* () {
    const [dev, task] = [yield* DevServers, yield* fakeTask]
    const [both, only] = [yield* server(task, true, ["127.0.0.2", "127.0.0.1"]), yield* server(task, true, ["127.0.0.2"])]
    yield* dev.notifyRunEnded(task)
    yield* dev.scan
    assert.deepStrictEqual(
      (yield* servers(task)).map((s) => [s.port, s.address] as const).toSorted(byPort),
      (
        [
          [both.port, "127.0.0.1"],
          [only.port, "127.0.0.2"],
        ] as const
      ).toSorted(byPort),
    )
  })
})
