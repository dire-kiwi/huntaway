import { assert, describe, it } from "@effect/vitest"
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { setImmediate } from "node:timers/promises"
import { Effect, Fiber, Layer, Stream } from "effect"
import type { Scope } from "effect"
import { TestClock } from "effect/testing"
import { fakeTask, TestRuns } from "@huntaway/testing"
import { Timestamp } from "@huntaway/contracts"
import type { BoardEvent, TaskId } from "@huntaway/contracts"
import { Events } from "../platform/Events.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { CHECK_EVERY, hasMappings, listenAddressOf, PortForwards, serveTarget, whyNotStarted } from "./PortForwards.ts"
import type { Gen } from "./tests/helpers.ts"

const SINCE = Timestamp.make("2026-11-23T00:00:00.000Z")
const HELP_V070 =
  "The arguments are port numbers, port ranges, and service names, either as separate arguments or\ncomma-separated. Ports are proxied to the same port on localhost."
const HELP_MAPPINGS =
  'The arguments are port numbers, port ranges, port mappings, Unix\nsocket paths, and service names. A\nport mapping "port:target" proxies a port elsewhere instead.'

const fakesDir = Effect.acquireRelease(
  Effect.sync(() => mkdtempSync(join(tmpdir(), "huntaway-tailcat-"))),
  (dir) => Effect.sync(() => rmSync(dir, { recursive: true, force: true })),
)
const fake = (dir: string, name: string, body: string) => {
  const file = join(dir, name)
  writeFileSync(file, `#!/bin/bash\n${body}\n`)
  chmodSync(file, 0o755)
  return file
}
const argsFile = (dir: string) => join(dir, "args")
const serving = (dir: string) =>
  fake(
    dir,
    "tailcat",
    `echo "$*" >> ${argsFile(dir)}\necho "# 🐈 Server listening with new address: tcFAKE$$" >&2\necho '{"listenAddr":"tcFAKE'$$'"}'\nexec sleep 600`,
  )
const withHelp = (help: string, version: string) => (dir: string) =>
  fake(
    dir,
    "tailcat-help",
    `if [ "$1 $2" = "serve --help" ]; then printf '%s\\n' '${help.replaceAll("'", "'\\''")}'; exit 0; fi\nif [ "$1" = version ]; then echo ${version}; exit 0; fi\necho "$*" >> ${argsFile(dir)}\necho '{"listenAddr":"tcFAKE'$$'"}'\nexec sleep 600`,
  )
const failing = (dir: string) =>
  fake(dir, "tailcat-fails", `echo "# Selected bootstrap relay region 302, San Francisco" >&2\necho "2026/11/23 11:53:01 couldn't reach the relay" >&2\nexit 1`)
const failingLate = (dir: string) =>
  fake(
    dir,
    "tailcat-fails-late",
    `setsid bash -c 'touch "$2"; while kill -0 "$1" 2>/dev/null; do sleep 0.01; done; sleep 0.2; echo "# no relay would take us" >&2' _ $$ ${join(dir, "late")} </dev/null >/dev/null &\necho "# Selected bootstrap relay region 302, San Francisco" >&2\nwhile [ ! -e ${join(dir, "late")} ]; do sleep 0.01; done\nexit 1`,
  )
const slowOn5101 = (dir: string) =>
  fake(
    dir,
    "tailcat-slow",
    `echo "$4" >> ${argsFile(dir)}\nif [ "$4" != 5101 ]; then echo '{"listenAddr":"tcQUICK'$$'"}'; exec sleep 600; fi\ntrap 'echo "{\\"listenAddr\\":\\"tcSLOW$$\\"}"' USR1\necho $$ > ${join(dir, "slow.pid.new")} && mv ${join(dir, "slow.pid.new")} ${join(dir, "slow.pid")}\nwhile :; do sleep 600 & wait $!; done`,
  )

const listOn = (task: TaskId, ports: ReadonlyArray<number>, address = "127.0.0.1") =>
  Effect.flatMap(TaskRepo, (repo) =>
    repo.write(task, { servers: ports.map((port) => ({ port, address, pid: 1, pgid: 1, command: "vite", since: SINCE, detached: false })) }, SINCE),
  )
const shownShared = (task: TaskId) =>
  Effect.flatMap(TaskRepo, (repo) => repo.get(task)).pipe(Effect.map((row) => (row?.servers ?? []).map((s) => [s.port, s.forwarded ?? null] as const)))
const nextShown = (live: Stream.Stream<BoardEvent>) =>
  live.pipe(
    Stream.filter((e) => e.type === "task"),
    Stream.map((e) => (e.type === "task" ? (e.task.servers[0]?.forwarded ?? null) : null)),
    Stream.runHead,
    Effect.map((o) => (o._tag === "Some" ? o.value : "no event")),
  )
const alive = (pid: number) => {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}
const waitUntil = (pred: () => boolean, limit: number) =>
  Effect.gen(function* () {
    for (let i = 0; i < limit; i++) {
      if (pred()) return true
      yield* Effect.promise(() => setImmediate())
    }
    return pred()
  })
const pidIn = (file: string) =>
  Effect.gen(function* () {
    if (!(yield* waitUntil(() => existsSync(file), 100_000))) return assert.fail(`${file} never appeared`)
    const pid = Number(readFileSync(file, "utf8"))
    return Number.isInteger(pid) && pid > 0 ? pid : assert.fail(`${file} has no pid`)
  })
const live = (tailcatBin: string | null) =>
  PortForwards.layer.pipe(Layer.provideMerge(TaskRepo.layer), Layer.provideMerge(TestRuns(undefined, tailcatBin === null ? {} : { tailcatBin })))
const test = <A>(
  name: string,
  tailcat: ((dir: string) => string) | null,
  body: (dir: string) => Gen<Scope.Scope | Layer.Success<ReturnType<typeof live>>, A>,
) =>
  it.effect(
    name,
    () =>
      Effect.scoped(
        Effect.flatMap(fakesDir, (dir) => Effect.gen(() => body(dir)).pipe(Effect.scoped, Effect.provide(live(tailcat === null ? null : tailcat(dir))))),
      ),
    20_000,
  )

describe("tailcat's output", () => {
  it("reads the address from `tailcat --json serve`", () => {
    assert.deepStrictEqual(
      ['{"listenAddr":"tcpGFwWCAniKg-_x9"}\n', "# 🐈 Server listening with new address: tcX", '{"listenAddr":"not an address"}'].map(listenAddressOf),
      ["tcpGFwWCAniKg-_x9", null, null],
    )
  })

  it("says why it didn't start", () => {
    assert.match(whyNotStarted(127, "", "tailcat"), /isn't installed on this host/)
    assert.strictEqual(whyNotStarted(1, "# Selected region\n2026 couldn't reach the relay\n\n", "tailcat"), "tailcat: 2026 couldn't reach the relay")
    assert.strictEqual(whyNotStarted(2, "", "tailcat"), "tailcat stopped with exit code 2 before it printed an address")
  })

  it("serves a server on another address than localhost through a port mapping", () => {
    for (const local of ["127.0.0.1", "::1", "0.0.0.0", "::"]) assert.strictEqual(serveTarget(5173, local), "5173")
    assert.deepStrictEqual([serveTarget(5173, "192.168.1.5"), serveTarget(5173, "fd7a::1")], ["5173:192.168.1.5:5173", "5173:[fd7a::1]:5173"])
    assert.deepStrictEqual([hasMappings(HELP_V070), hasMappings(HELP_MAPPINGS)], [false, true])
  })
})

describe("PortForwards", () => {
  test("shares a task's server once, until the task no longer lists it", serving, function* (dir) {
    const [forwards, task] = [yield* PortForwards, yield* fakeTask]
    yield* listOn(task, [4173])
    const watch = yield* (yield* Events).watch(undefined)
    const first = yield* forwards.forward(task, 4173)
    assert.match(first.address, /^tcFAKE\d+$/)
    assert.strictEqual(first.port, 4173)
    assert.isString(first.since)
    assert.deepStrictEqual([yield* shownShared(task), yield* nextShown(watch.live)], [[[4173, first.since ?? null]], first.since])
    assert.include(readFileSync(argsFile(dir), "utf8"), "--json serve --key=new 4173")
    assert.deepStrictEqual(yield* forwards.forward(task, 4173), first)
    const other = yield* Effect.flip(forwards.forward(task, 4174))
    assert.deepStrictEqual([other._tag, other._tag === "NotFound" ? other.what : ""], ["NotFound", "server"])
    assert.strictEqual((yield* Effect.flip(forwards.forward(task, 0)))._tag, "Invalid")
    const pid = Number(first.address.slice("tcFAKE".length))
    yield* listOn(task, [])
    yield* TestClock.adjust(CHECK_EVERY)
    assert.isTrue(yield* waitUntil(() => !alive(pid), 10_000))
    yield* listOn(task, [4173])
    assert.notStrictEqual((yield* forwards.forward(task, 4173)).address, first.address)
  })

  test("shows the share ended when tailcat exits, and asks again for a new one", serving, function* () {
    const [forwards, task] = [yield* PortForwards, yield* fakeTask]
    yield* listOn(task, [4180])
    const first = yield* forwards.forward(task, 4180)
    assert.deepStrictEqual(yield* shownShared(task), [[4180, first.since ?? null]])
    yield* listOn(task, [4180])
    yield* TestClock.adjust(CHECK_EVERY)
    assert.deepStrictEqual(yield* shownShared(task), [[4180, first.since ?? null]])
    const watch = yield* (yield* Events).watch(undefined)
    process.kill(Number(first.address.slice("tcFAKE".length)), "SIGTERM")
    assert.deepStrictEqual([yield* nextShown(watch.live), yield* shownShared(task)], [null, [[4180, null]]])
    yield* TestClock.adjust("1 second")
    const second = yield* forwards.forward(task, 4180)
    assert.notStrictEqual(second.address, first.address)
    assert.deepStrictEqual(yield* shownShared(task), [[4180, second.since ?? null]])
  })

  test("shows no server shared as the board starts", null, function* () {
    const task = yield* fakeTask
    const server = { port: 4190, address: "127.0.0.1", pid: 1, pgid: 1, command: "vite", since: SINCE, detached: false }
    yield* (yield* TaskRepo).write(
      task,
      {
        servers: [
          { ...server, forwarded: SINCE },
          { ...server, port: 4191 },
        ],
      },
      SINCE,
    )
    yield* Layer.build(PortForwards.reset)
    assert.deepStrictEqual(yield* shownShared(task), [
      [4190, null],
      [4191, null],
    ])
  })

  for (const [name, bin, port, addr, expected] of [
    ["says what tailcat said when it doesn't start", failing, 5000, "127.0.0.1", "tailcat: 2026/11/23 11:53:01 couldn't reach the relay"],
    ["says tailcat isn't installed", null, 5000, "127.0.0.1", /tailcat isn't installed on this host/],
    ["says tailcat's reason when the last of its stderr comes after it exits", failingLate, 5000, "127.0.0.1", "tailcat: no relay would take us"],
    ["says tailcat isn't installed when asked to share a server on another address", null, 5400, "192.168.1.5", /tailcat isn't installed on this host/],
  ] as const) {
    test(name, bin, function* () {
      const task = yield* fakeTask
      yield* listOn(task, [port], addr)
      const e = yield* Effect.flip((yield* PortForwards).forward(task, port))
      assert.strictEqual(e._tag, "Unavailable")
      const reason = e._tag === "Unavailable" ? e.reason : ""
      if (typeof expected === "string") assert.strictEqual(reason, expected)
      else assert.match(reason, expected)
    })
  }

  test("a slow start doesn't hold up another port's, and two asks of one port start one tailcat", slowOn5101, function* (dir) {
    const [forwards, task, other] = [yield* PortForwards, yield* fakeTask, yield* fakeTask]
    yield* listOn(task, [5101, 5102])
    yield* listOn(other, [5103])
    const [first, second] = [yield* Effect.forkChild(forwards.forward(task, 5101)), yield* Effect.forkChild(forwards.forward(task, 5101))]
    const pid = yield* pidIn(join(dir, "slow.pid"))
    assert.match((yield* forwards.forward(task, 5102)).address, /^tcQUICK\d+$/)
    assert.match((yield* forwards.forward(other, 5103)).address, /^tcQUICK\d+$/)
    process.kill(pid, "SIGUSR1")
    const a = yield* Fiber.join(first)
    assert.strictEqual(a.address, `tcSLOW${pid}`)
    assert.deepStrictEqual(yield* Fiber.join(second), a)
    assert.deepStrictEqual(
      readFileSync(argsFile(dir), "utf8")
        .split("\n")
        .filter((l) => l === "5101"),
      ["5101"],
    )
  })

  test("shares a server on another address with a tailcat that has port mappings", withHelp(HELP_MAPPINGS, "v0.8.0"), function* (dir) {
    const [forwards, task, other] = [yield* PortForwards, yield* fakeTask, yield* fakeTask]
    yield* listOn(task, [5200], "192.168.1.5")
    yield* listOn(other, [5201], "fd7a::1")
    assert.match((yield* forwards.forward(task, 5200)).address, /^tcFAKE\d+$/)
    assert.match((yield* forwards.forward(other, 5201)).address, /^tcFAKE\d+$/)
    assert.deepStrictEqual(readFileSync(argsFile(dir), "utf8").trim().split("\n"), [
      "--json serve --key=new 5200:192.168.1.5:5200",
      "--json serve --key=new 5201:[fd7a::1]:5201",
    ])
  })

  test("says why it can't share a server on another address with a tailcat without port mappings", withHelp(HELP_V070, "v0.7.0"), function* (dir) {
    const [forwards, task, other] = [yield* PortForwards, yield* fakeTask, yield* fakeTask]
    yield* listOn(task, [5300], "192.168.1.5")
    const e = yield* Effect.flip(forwards.forward(task, 5300))
    assert.deepStrictEqual(
      [e._tag, e._tag === "Unavailable" ? e.reason : ""],
      ["Unavailable", "listens only on 192.168.1.5; tailcat v0.7.0 can only share servers on localhost"],
    )
    assert.isFalse(existsSync(argsFile(dir)))
    yield* listOn(other, [5301], "0.0.0.0")
    assert.match((yield* forwards.forward(other, 5301)).address, /^tcFAKE\d+$/)
    assert.strictEqual(readFileSync(argsFile(dir), "utf8"), "--json serve --key=new 5301\n")
  })
})
