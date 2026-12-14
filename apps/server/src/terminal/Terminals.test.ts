import { spawnSync } from "node:child_process"
import { assert, describe, it } from "@effect/vitest"
import { Context, Effect, Fiber, Layer, Queue, Ref, type Scope } from "effect"
import { Socket } from "effect/socket"
import { TestClock } from "effect/testing"
import { fakeSocket, gitRepo, TestBoard, type SentFrame } from "@huntaway/testing"
import { TaskId, type Project, type Task } from "@huntaway/contracts"
import { Worktrees } from "../git/Worktrees.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { Actor } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Proc, type RunOptions } from "../platform/Proc.ts"
import { SERVE_ENV } from "../platform/ServerConfig.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { READY } from "./attach.ts"
import { Pty } from "./Pty.ts"
import { Terminals, TICKET_MS, TOOL_LEASE_MS } from "./Terminals.ts"
import { socketPath } from "./tmux.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"
const hasTmux = spawnSync("tmux", ["-V"]).status === 0 && spawnSync("python3", ["-V"]).status === 0

type Runs = ReadonlyArray<{ readonly command: string; readonly args: ReadonlyArray<string>; readonly env: RunOptions["env"] }>
class Ran extends Context.Service<Ran, Ref.Ref<Runs>>()("huntaway-server/terminal/Terminals.test/Ran") {}

const rec = <A, E, R>(ran: Ref.Ref<Runs>, command: string, args: ReadonlyArray<string>, env: RunOptions["env"], eff: Effect.Effect<A, E, R>) =>
  Effect.andThen(
    Ref.update(ran, (l) => [...l, { command, args, env }]),
    eff,
  )
const Recording = Layer.effect(
  Proc,
  Effect.gen(function* () {
    const [real, ran] = [yield* Proc, yield* Ran]
    return Proc.of({ run: (c, a, o) => rec(ran, c, a, o?.env, real.run(c, a, o)) })
  }),
)
const RecordingPty = Layer.effect(
  Pty,
  Effect.gen(function* () {
    const [real, ran] = [yield* Pty, yield* Ran]
    return Pty.of({ spawn: (c, a, o) => rec(ran, c, a, o.env, real.spawn(c, a, o)) })
  }),
)

const board = Layer.merge(TestBoard(), Layer.effect(Ran, Ref.make<Runs>([])))
const layer = Layer.fresh(Terminals.layer).pipe(
  Layer.provide(Layer.mergeAll(Recording, RecordingPty.pipe(Layer.provide(Pty.layer)))),
  Layer.provideMerge(board),
)
type Env = Layer.Success<typeof board> | Scope.Scope

const newTask = (p: Project, title = "Do it") => Effect.flatMap(Tasks, (tasks) => tasks.create({ project_id: p.id, title }, Actor.user)).pipe(Effect.orDie)
const text = (f: SentFrame) => (f instanceof Uint8Array ? new TextDecoder().decode(f) : Socket.isCloseEvent(f) ? `<close ${f.code}>` : f)

const attach = (task: Task, tool: string | null = null) =>
  Effect.gen(function* () {
    const terminals = yield* Terminals
    const [ticket, s] = [yield* terminals.open(task.id, tool), yield* fakeSocket]
    const fiber = yield* terminals.serve(ticket, { cols: 400, rows: 30 }, Effect.succeed(s.socket)).pipe(Effect.scoped, Effect.forkChild)
    assert.strictEqual(yield* Queue.take(s.sent), READY)
    const until = (want: string) =>
      Effect.gen(function* () {
        let seen = ""
        while (!seen.includes(want)) {
          const f = yield* Queue.take(s.sent)
          if (Socket.isCloseEvent(f)) return f
          seen += text(f)
        }
        return seen
      })
    const closed = Effect.gen(function* () {
      for (;;) {
        const f = yield* Queue.take(s.sent)
        if (Socket.isCloseEvent(f)) return { code: f.code, reason: f.reason }
      }
    })
    return { ...s, fiber, until, closed, type: (line: string) => s.send(new TextEncoder().encode(line)), ticket }
  })

const sessions = Effect.flatMap(DataDir, (d) =>
  Effect.flatMap(Proc, (p) => p.run("tmux", ["-S", socketPath(d.root), "list-sessions", "-F", "#{session_name}"])),
).pipe(
  Effect.map((out) =>
    out.code === 0
      ? out.stdout
          .split("\n")
          .filter((l) => l !== "")
          .toSorted()
      : [],
  ),
  Effect.orDie,
)

const mkCtx = Effect.gen(function* () {
  const [proc, terminals, dataDir, repo, profile] = [
    yield* Proc,
    yield* Terminals,
    yield* DataDir,
    yield* gitRepo,
    yield* (yield* Profiles).create({ name: "p" }),
  ]
  const p = yield* (yield* Projects).create({ profile_id: profile.id, name: "x", key: "X", repo_path: repo, base_branch: "main" }).pipe(Effect.orDie)
  const sock = socketPath(dataDir.root)
  yield* Effect.addFinalizer(() => proc.run("tmux", ["-S", sock, "kill-server"]).pipe(Effect.ignore))
  return { proc, terminals, sock, dataDir, p }
})
type Ctx = Effect.Success<typeof mkCtx>
const runTest = (mode: "live" | "effect", name: string, f: (ctx: Ctx) => Generator<Effect.Effect<unknown, object | string | void, Env>, void, never>) =>
  it[mode](name, () => Effect.flatMap(mkCtx, (ctx) => Effect.gen(() => f(ctx))).pipe(Effect.scoped, Effect.provide(layer)))

describe.skipIf(!hasTmux)("Terminals", () => {
  runTest("live", "a task's shell runs in its own data-dir tmux server with scrubbed env, and closes 1000", function* ({ terminals, sock, dataDir, p }) {
    const task = yield* newTask(p)
    assert.deepStrictEqual(yield* terminals.status(task.id, null), { available: true, running: false, cwd: p.repo_path, reason: null, tool: null })
    const t = yield* attach(task)
    assert.isTrue((yield* terminals.status(task.id, null)).running)
    yield* t.type('echo "OK:$PWD:$TMPDIR:$COLORTERM"\r')
    assert.isString(yield* t.until(`OK:${p.repo_path}:${(yield* TaskTmp).dir(task)}:truecolor`))
    yield* terminals.kill(task.id, null)
    assert.deepStrictEqual(yield* t.closed, { code: 1000, reason: "Session ended" })
    yield* Fiber.join(t.fiber)
    assert.isFalse((yield* terminals.status(task.id, null)).running)
    const t2 = yield* attach(task)
    yield* t2.type("exit\r")
    assert.strictEqual((yield* t2.closed).code, 1000)
    assert.isTrue(sock.startsWith(`${dataDir.root}/`))
    assert.notInclude(sock, "/issue-agent/")
    assert.notMatch(sock, /\/tmux-\d+\/default$/)
    const ran = (yield* Ref.get(yield* Ran)).filter((r) => r.command === "tmux" || r.args.includes("tmux"))
    assert.isAbove(ran.length, 3)
    for (const r of ran) {
      if (r.args.length === 1 && r.args[0] === "-V") continue
      const args = r.command === "tmux" ? r.args : r.args.slice(r.args.indexOf("tmux") + 1)
      assert.deepStrictEqual(args.slice(0, 2), ["-S", sock], args.join(" "))
      assert.notInclude(args, "-L")
      for (const name of ["TMUX", ...SERVE_ENV]) assert.isTrue(r.env !== undefined && name in r.env && r.env[name] === undefined, name)
    }
  })

  runTest("live", "a ticket opens once; a tool runs in its session; killAll ends shell and tools", function* ({ terminals, p }) {
    const cmd = "printf 'TOOL-%s\\n' \"$IA_TOOL_NAME\"; exec cat"
    yield* (yield* HostSettings).update({ terminal_tools: [{ id: "lg", name: "lazy", command: cmd }] })
    const [task, other] = [yield* newTask(p), yield* newTask(p, "Other")]
    const tool = yield* attach(task, "lg")
    assert.isString(yield* tool.until("TOOL-lazy"))
    const [shell, keep] = [yield* attach(task), yield* attach(other)]
    assert.deepStrictEqual((yield* terminals.status(task.id, "lg")).tool, { id: "lg", name: "lazy", command: cmd })
    const again = yield* fakeSocket
    assert.strictEqual(
      (yield* Effect.flip(terminals.serve(tool.ticket, { cols: 80, rows: 24 }, Effect.succeed(again.socket)).pipe(Effect.scoped)))._tag,
      "TicketInvalid",
    )
    assert.strictEqual((yield* Effect.flip(terminals.open(task.id, "nope")))._tag, "ToolNotFound")
    const gone = TaskId.make("gone")
    for (const e of [terminals.status(gone, null), terminals.open(gone, null), terminals.kill(gone, null), terminals.keepalive(gone, "lg")]) {
      assert.strictEqual((yield* Effect.flip(e))._tag, "TaskNotFound")
    }
    assert.deepStrictEqual(yield* sessions, [`ia-${other.id}`, `ia-${task.id}`, `ia-${task.id}~lg`].toSorted())
    yield* terminals.killAll(task.id)
    assert.deepStrictEqual([(yield* tool.closed).code, (yield* shell.closed).code, yield* sessions], [1000, 1000, [`ia-${other.id}`]])
    yield* keep.hangUp
    yield* Fiber.join(keep.fiber)
    assert.deepStrictEqual(yield* sessions, [`ia-${other.id}`])
  })

  runTest("effect", "tickets expire after a minute; reaper ends idle tool sessions and orphan sessions", function* ({ proc, terminals, sock, p }) {
    yield* (yield* HostSettings).update({ terminal_tools: [{ id: "c", name: "cat", command: "exec cat" }] })
    const task = yield* newTask(p)
    const late = yield* terminals.open(task.id, null)
    yield* TestClock.adjust(TICKET_MS + 1)
    const s = yield* fakeSocket
    assert.strictEqual((yield* Effect.flip(terminals.serve(late, { cols: 80, rows: 24 }, Effect.succeed(s.socket)).pipe(Effect.scoped)))._tag, "TicketInvalid")
    for (const tool of ["c", null]) {
      const t = yield* attach(task, tool)
      yield* t.hangUp
      yield* Fiber.join(t.fiber)
    }
    yield* proc.run("tmux", ["-S", sock, "new-session", "-d", "-s", "ia-gone", "--", "/bin/sh", "-c", "exec cat"]).pipe(Effect.orDie)
    yield* terminals.reap
    assert.deepStrictEqual(yield* sessions, [`ia-${task.id}`, `ia-${task.id}~c`].toSorted())
    yield* TestClock.adjust(TOOL_LEASE_MS - 1000)
    yield* terminals.keepalive(task.id, "c")
    yield* TestClock.adjust(TOOL_LEASE_MS - 1000)
    yield* terminals.reap
    assert.deepStrictEqual(yield* sessions, [`ia-${task.id}`, `ia-${task.id}~c`].toSorted())
    yield* TestClock.adjust(2000)
    yield* terminals.reap
    assert.deepStrictEqual(yield* sessions, [`ia-${task.id}`])
  })

  runTest("live", "a task's terminals end when it's done, deleted, or its worktree is torn down", function* ({ p }) {
    const [done, deleted, torn] = [yield* newTask(p, "Done"), yield* newTask(p, "Deleted"), yield* newTask(p, "Torn down")]
    yield* (yield* Worktrees).setup(torn.id)
    for (const t of [done, deleted, torn]) yield* Effect.flatMap(attach(t), (a) => Effect.andThen(a.hangUp, Fiber.join(a.fiber)))
    assert.strictEqual((yield* sessions).length, 3)
    yield* (yield* Tasks).change(done.id, () => ({ status: "done" }), Actor.board)
    yield* (yield* TaskDeletion).delete(deleted.id, { deleteBranch: false }, Actor.user)
    yield* (yield* Reactor).idle
    assert.deepStrictEqual(yield* sessions, [`ia-${torn.id}`])
    yield* (yield* Worktrees).teardown(torn.id, { force: true, deleteBranch: false })
    assert.deepStrictEqual(yield* sessions, [])
  })
})
