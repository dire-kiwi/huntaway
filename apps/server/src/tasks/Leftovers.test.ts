import { spawn } from "node:child_process"
import { randomBytes } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { describe, it } from "@effect/vitest"
import { Effect, Layer, Schedule } from "effect"
import type { Scope } from "effect"
import type { SecureRandom } from "effect/crypto"
import type { SqlClient } from "effect/sql"
import { TestPlatform } from "@huntaway/testing"
import type { TaskId } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { TASK_ENV } from "../runs/devServers/proc.ts"
import { agentMayHaveStarted, foldersIn, Leftovers } from "./Leftovers.ts"
import type { LeftoverProc } from "./Leftovers.ts"
import { folder, TaskTmp } from "./TaskTmp.ts"
import { deq, eq, isFalse, isTrue, newTask, setTask } from "./tests/helpers.ts"

const SERVER = `const { spawn } = require("node:child_process"); const tag = process.argv[process.argv.indexOf("--name") + 1]; spawn(process.execPath, ["-e", "setInterval(() => {}, 1e9) /* fake:" + tag + "-child */"], { stdio: "ignore" }); setInterval(() => {}, 1e9);`
const SHIM = `const { spawn } = require("node:child_process"); const tag = process.argv[process.argv.length - 1]; const helper = "require('node:child_process').spawn(process.execPath, ['-e', 'setInterval(() => {}, 1e9) /* fake:" + tag + "-helper */'], { stdio: 'ignore' }); setInterval(() => {}, 1e9)"; spawn(process.execPath, ["-e", helper + " /* fake:" + tag + "-agent */"], { stdio: "ignore", detached: true }); setInterval(() => {}, 1e9);`
const STARTS_ONE = `const { spawn } = require("node:child_process"); const arg = (n) => process.argv[process.argv.indexOf(n) + 1]; process.on("SIGTERM", () => { spawn(process.execPath, [arg("--late-exe"), "serve", "--data-dir", arg("--late-data"), "--name", "late-b"], { stdio: "ignore", detached: true }).unref(); setTimeout(() => process.exit(0), 500); }); setInterval(() => {}, 1e9);`

const RUN = { IA_LEFTOVERS_TEST_RUN: `${process.pid}-${randomBytes(6).toString("hex")}` }
const RUN_ENV = `IA_LEFTOVERS_TEST_RUN=${RUN.IA_LEFTOVERS_TEST_RUN}`
const thisRuns = (pid: number): boolean => {
  try {
    return readFileSync(`/proc/${pid}/environ`, "utf8").split("\0").includes(RUN_ENV)
  } catch {
    return false
  }
}
const tagOf = (p: LeftoverProc): string | undefined => {
  const m = [...p.cmd.matchAll(/\/\* fake:(\S+) \*\//g)].pop()?.[1]
  return (
    m ??
    /--name (\S+)|-- agent (\S+)$/
      .exec(p.cmd)
      ?.slice(1)
      .find((t) => t !== undefined)
  )
}

const fakes = Effect.gen(function* () {
  const out = new Map<string, LeftoverProc>()
  for (const p of (yield* (yield* Leftovers).list) ?? []) {
    const tag = tagOf(p)
    if (tag !== undefined && p.cmd.includes(process.execPath) && thisRuns(p.pid)) out.set(tag, p)
  }
  return out
})

const running = (tags: ReadonlyArray<string>) =>
  fakes.pipe(
    Effect.filterOrFail(
      (f) => tags.every((t) => f.has(t)),
      (f) => `didn't start: ${tags.filter((t) => !f.has(t)).join(", ")}`,
    ),
    Effect.retry({ schedule: Schedule.spaced("50 millis"), times: 200 }),
    Effect.orDie,
  )

const matchesAny = (tag: string, prefixes: ReadonlyArray<string>) => prefixes.some((s) => tag === s || tag.startsWith(`${s}-`))
type Env = TaskTmp | Leftovers | SqlClient.SqlClient | SecureRandom.SecureRandom | DataDir | Scope.Scope

const cleanup = (started: ReadonlyArray<string>) =>
  Effect.addFinalizer(() =>
    Effect.gen(function* () {
      const leftovers = yield* Leftovers
      for (let i = 0; i < 5; i++) {
        const left = [...(yield* fakes).entries()].filter(([t]) => matchesAny(t, started)).map(([, p]) => p)
        if (left.length === 0) break
        yield* leftovers.stop(left, 2000)
      }
    }),
  )

const start = (args: ReadonlyArray<string>, cwd?: string, env: NodeJS.ProcessEnv = process.env) =>
  Effect.sync(() => spawn(process.execPath, args, { cwd, env: { ...env, ...RUN }, stdio: "ignore", detached: true }).unref())
const writeFile = (path: string, text: string) => {
  mkdirSync(dirname(path), { recursive: true })
  writeFileSync(path, text)
}
const main = (d: string) => join(d, "server-ts", "src", "main.js")
const serve = (exe: string, dataDir: string, tag: string) => [exe, "serve", "--host", "127.0.0.1", "--port", "0", "--data-dir", dataDir, "--name", tag]
const srv = (exe: string, dataDir: string, tag: string) => [exe, "serve", "--data-dir", dataDir, "--name", tag]
const shim = (exe: string, runDir: string, tag: string) => [exe, runDir, "--", "agent", tag]
const withChildren = (tags: ReadonlyArray<string>) => [...tags, ...tags.map((t) => `${t}-child`)]
const isDead = (left: ReadonlyMap<string, LeftoverProc>, tag: string) => !left.has(tag) && !left.has(`${tag}-child`)
const isAlive = (left: ReadonlyMap<string, LeftoverProc>, tag: string) => left.has(tag) && left.has(`${tag}-child`)
const done = (id: TaskId) => setTask(id, { status: "done" })
const mkServer = (sub: string, code = SERVER) =>
  Effect.map(DataDir, (d) => {
    const exe = main(join(d.root, sub))
    writeFile(exe, code)
    return exe
  })
const mkDir = (root: string, t: TaskId, sub = "ia-test-x") => {
  const d = join(root, folder(t), sub)
  mkdirSync(d, { recursive: true })
  return d
}
const testLive =
  (name: string) =>
  <E>(body: Effect.Effect<void, E, Env>) =>
    it.live(name, () => body.pipe(Effect.scoped, Effect.provide(TaskTmp.layer.pipe(Layer.provideMerge(Leftovers.layer), Layer.provideMerge(TestPlatform())))), {
      timeout: 60_000,
    })

describe("agentMayHaveStarted", () => {
  it("goes by whether the environment names a task or is intact", () => {
    for (const [env, want, label] of [
      [null, true, "unknown"],
      ["\0".repeat(64), true, "zeroed"],
      ["ess --enable-features=X\0\0\0", true, "the tail of a command line, as Chromium leaves it"],
      ["HOME=/home/u\0PATH=/usr/bin\0HUNTAWAY_TASK_ID=t\0", true, "an agent's"],
      ["HOME=/home/u\0PATH=/usr/bin\0TERM=xterm\0", false, "the user's"],
    ] as const)
      eq(agentMayHaveStarted(env), want, label)
  })
})

describe.skipIf(process.platform !== "linux")("Leftovers", () => {
  testLive("a task's servers, shims and agents are stopped, and nothing else")(
    Effect.gen(function* () {
      const leftovers = yield* Leftovers
      const base = `${(yield* DataDir).root}/leftovers`
      const p = (...s: ReadonlyArray<string>) => join(base, ...s)
      const [troot, link, wt, otherWt, board, elsewhere] = [
        p("tmp-root"),
        p("link"),
        p("worktrees", "1-task"),
        p("worktrees", "2-other"),
        p("board"),
        p("release"),
      ]
      const [mine, theirs, mLink] = [join(troot, "aaaaaaaaaaaa"), join(troot, "bbbbbbbbbbbb"), join(link, "aaaaaaaaaaaa")]
      for (const d of [mine, theirs]) mkdirSync(d, { recursive: true })
      symlinkSync(troot, link)
      for (const d of [wt, otherWt, elsewhere]) writeFile(main(d), SERVER)
      const [wtShim, relShim, relMain, wtMain] = [join(wt, "server", "target", "debug", "ia-shim"), join(elsewhere, "ia-shim"), main(elsewhere), main(wt)]
      writeFile(wtShim, SHIM)
      writeFile(relShim, SHIM)
      const stopped = ["by-tmp", "by-link", "by-wt", "relative", "shim-of-dead", "shim-by-wt"]
      const kept = ["their-tmp", "their-wt", "board", "board-shim", "their-shim"]
      yield* cleanup([...stopped, ...kept])
      for (const [args, cwd] of [
        [serve(relMain, join(mine, "ia-test-1"), "by-tmp")],
        [serve(relMain, join(mLink, "ia-test-2"), "by-link")],
        [serve(wtMain, p("custom", "ia-test-3"), "by-wt")],
        [serve(join("server-ts", "src", "main.js"), "rel-data", "relative"), wt],
        [shim(relShim, join(mLink, "ia-test-9", "runs", "r1"), "shim-of-dead")],
        [shim(wtShim, p("custom", "ia-test-3", "runs", "r2"), "shim-by-wt")],
        [serve(wtMain, join(theirs, "ia-test-4"), "their-tmp")],
        [serve(main(otherWt), p("custom", "ia-test-5"), "their-wt")],
        [serve(wtMain, board, "board")],
        [shim(wtShim, join(board, "runs", "r3"), "board-shim")],
        [shim(relShim, join(theirs, "ia-test-4", "runs", "r4"), "their-shim")],
      ] as ReadonlyArray<readonly [ReadonlyArray<string>, string?]>)
        yield* start(args, cwd)
      const shims = ["shim-of-dead", "shim-by-wt", "board-shim", "their-shim"]
      const servers = [...stopped, ...kept].filter((t) => !shims.includes(t))
      const all = [...withChildren(servers), ...shims, ...shims.flatMap((t) => [`${t}-agent`, `${t}-helper`])]
      yield* running(all)
      const ours = (tag: string) => matchesAny(tag, stopped)
      const scope = { tmp: [mLink], worktrees: [wt], data_dir: board, tmp_roots: [link] }
      const byTag = new Map([...(yield* fakes)].map(([t, proc]) => [proc.pid, t]))
      const tags = (procs: ReadonlyArray<LeftoverProc>) =>
        Effect.map(leftovers.find(procs, scope), (found) =>
          found
            .map((proc) => byTag.get(proc.pid))
            .filter((t): t is string => t !== undefined)
            .toSorted(),
        )
      const want = all.filter(ours).toSorted()
      deq(yield* tags((yield* leftovers.list) ?? []), want)
      deq(yield* tags(yield* leftovers.listPs), want)
      isTrue((yield* leftovers.stopTask(scope, "test")).length >= want.length)
      const left = yield* fakes
      deq([...left.keys()].filter(ours), [], "the task's processes are stopped")
      deq(
        all.filter((t) => !ours(t) && !left.has(t)),
        [],
        "the others are left alone",
      )
    }),
  )

  testLive("a done task's test server is stopped with its folder, or once its folder has gone")(
    Effect.gen(function* () {
      const [tmp, leftovers, exe] = [yield* TaskTmp, yield* Leftovers, yield* mkServer("rel")]
      const [a, b, open] = [(yield* newTask()).id, (yield* newTask()).id, (yield* newTask()).id]
      const tags = ["done-a", "gone-b", "open"]
      yield* cleanup(tags)
      for (const [t, tag] of [
        [a, "done-a"],
        [b, "gone-b"],
        [open, "open"],
      ] as const)
        yield* start(srv(exe, mkDir(tmp.root, t), tag))
      yield* running(withChildren(tags))
      deq([...foldersIn((yield* leftovers.list) ?? [], [tmp.root])].toSorted(), [a, b, open].map(folder).toSorted())
      yield* done(a)
      isTrue(yield* tmp.remove(folder(a)))
      isFalse((yield* fakes).has("done-a"))
      isTrue((yield* fakes).has("gone-b"))
      for (const t of [b, open]) rmSync(join(tmp.root, folder(t)), { recursive: true })
      eq(yield* tmp.sweep, 0)
      isTrue((yield* fakes).has("gone-b"), "not while its task is open")
      yield* done(b)
      yield* tmp.sweep
      const left = yield* fakes
      isTrue(isDead(left, "gone-b"))
      isTrue(isAlive(left, "open"), "an open task's server is left alone")
      isFalse(existsSync(join(tmp.root, folder(a))))
    }),
  )

  testLive("relative data dir and removed root still stop done task servers")(
    Effect.gen(function* () {
      const [tmp, exe] = [yield* TaskTmp, yield* mkServer("rel")]
      const [a, b] = [(yield* newTask()).id, (yield* newTask()).id]
      mkDir(tmp.root, a, "ia-test-rel")
      const dataB = mkDir(tmp.root, b)
      yield* cleanup(["rel-a", "rootless"])
      yield* start(srv(exe, "ia-test-rel", "rel-a"), join(tmp.root, folder(a)))
      yield* start(srv(exe, dataB, "rootless"))
      yield* running(withChildren(["rel-a", "rootless"]))
      yield* done(a)
      isTrue(yield* tmp.remove(folder(a)))
      isTrue(isDead(yield* fakes, "rel-a"))
      yield* done(b)
      rmSync(tmp.root, { recursive: true })
      eq(yield* tmp.sweep, 0)
      isTrue(isDead(yield* fakes, "rootless"))
    }),
  )

  testLive("a program an agent left naming a done task's temp folder is stopped with it, or once it has gone")(
    Effect.gen(function* () {
      const tmp = yield* TaskTmp
      const [a, gone, open] = [(yield* newTask()).id, (yield* newTask()).id, (yield* newTask()).id]
      const exe = join((yield* DataDir).root, "browser", "chrome.js")
      writeFile(exe, SERVER)
      const [pa, pg, po] = [mkDir(tmp.root, a, "profile"), mkDir(tmp.root, gone, "profile"), mkDir(tmp.root, open, "profile")]
      const wiped: NodeJS.ProcessEnv = {}
      const users = Object.fromEntries(Object.entries(process.env).filter(([k]) => k !== TASK_ENV))
      const tags = ["browser-a", "browser-gone", "browser-open", "viewer-a"]
      yield* cleanup(tags)
      yield* start([exe, "--headless", `--user-data-dir=${pa}`, "--name", "browser-a"], undefined, wiped)
      yield* start([exe, "--headless", `--user-data-dir=${pg}`, "--name", "browser-gone"], undefined, { ...users, [TASK_ENV]: gone })
      yield* start([exe, "--headless", `--user-data-dir=${po}`, "--name", "browser-open"], undefined, wiped)
      yield* start([exe, `${pa}/board.png`, "--name", "viewer-a"], undefined, users)
      yield* running(withChildren(tags))
      yield* done(a)
      isTrue(yield* tmp.remove(folder(a)))
      let left = yield* fakes
      isTrue(isDead(left, "browser-a"), "stopped with its folder")
      isTrue(isAlive(left, "viewer-a"), "the user's is left alone")
      for (const t of [gone, open]) rmSync(join(tmp.root, folder(t)), { recursive: true })
      yield* done(gone)
      yield* tmp.sweep
      left = yield* fakes
      isTrue(isDead(left, "browser-gone"), "stopped once its folder has gone")
      isTrue(isAlive(left, "browser-open"), "an open task's is left alone")
    }),
  )

  testLive("each gone folder's processes are listed afresh")(
    Effect.gen(function* () {
      const [tmp, exe, exeA] = [yield* TaskTmp, yield* mkServer("late"), yield* mkServer("a", STARTS_ONE)]
      const [a, b] = [(yield* newTask()).id, (yield* newTask()).id]
      const [da, db] = [mkDir(tmp.root, a), mkDir(tmp.root, b)]
      const tags = ["first-a", "first-b", "late-b"]
      yield* cleanup(tags)
      yield* start([...srv(exeA, da, "first-a"), "--late-exe", exe, "--late-data", db])
      yield* running(["first-a"])
      yield* start(srv(exe, db, "first-b"))
      yield* running(withChildren(["first-b"]))
      for (const t of [a, b]) {
        yield* done(t)
        rmSync(join(tmp.root, folder(t)), { recursive: true })
      }
      yield* tmp.sweep
      deq(
        [...(yield* fakes)].filter(([t]) => matchesAny(t, tags)).map(([t, proc]) => `${t} ${proc.pid} ${proc.start}`),
        [],
      )
    }),
  )
})
