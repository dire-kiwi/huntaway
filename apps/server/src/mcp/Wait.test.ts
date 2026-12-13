import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Fiber, FileSystem, Ref, Result, Stream } from "effect"
import type { Layer, Scope } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { AgentWait, RunId, Task, WaitTask } from "@huntaway/contracts"
import { fakeGitHub } from "@huntaway/testing"
import type { FakeAgent, FakeGitHub, FakeGitHubState } from "@huntaway/testing"
import { decodeLine } from "../agents/claude/lines.ts"
import { GIVE_UP, PrPoll, PrWatch } from "../github/PrWatch.ts"
import { EVENTS, newsOf } from "../github/prWatch/pr.ts"
import { github, onGitHub, pull7, setOrigin } from "../github/tests/pullRequests.ts"
import { Actor } from "../platform/Changes.ts"
import { toJson } from "../platform/columns.ts"
import { Proc } from "../platform/Proc.ts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Runs } from "../runs/Runs.ts"
import { isActivity, isWaitTool, subagentEnd } from "../runs/RunWaits.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { agentOn, at, call, deep, eq, err, inc, ok, pick, profile, project, task } from "./tools/tests/board.ts"
import { approvalOf, change, feed, reload, repoOf, WaitBoard, waitingOn, waitOk, waitThen } from "./tools/tests/wait.ts"
import type { CommandInput } from "./wait/CommandApproval.ts"
import { LAUNCH } from "./wait/command.ts"
import { endedName, note, period, tasksChanged } from "./wait/ended.ts"
import type { Ended } from "./wait/ended.ts"

const lineOf = (v: unknown) =>
  Effect.map(toJson(v), (text) => {
    const d = decodeLine(text)
    return Result.isSuccess(d) ? d.success : assert.fail("not a line")
  })
const endOf = (v: Record<string, unknown>) =>
  Effect.map(lineOf({ type: "system", ...v }), (l) =>
    l.type === "system" && (l.subtype === "task_notification" || l.subtype === "task_updated") ? subagentEnd(l) : assert.fail("not a task line"),
  )
const toolCall = (id: string, name: string, parent: string | null) => ({
  type: "assistant",
  parent_tool_use_id: parent,
  message: { content: [{ type: "tool_use", id, name, input: {} }] },
})
const req = (r: { readonly seconds?: number; readonly tasks?: number; readonly command?: string; readonly pullRequest?: boolean }) =>
  period({ seconds: r.seconds ?? null, tasks: Array.from({ length: r.tasks ?? 0 }), command: r.command ?? null, pullRequest: r.pullRequest ?? false })
const endedOn = (ids: ReadonlyArray<string>, reviews?: ReadonlyArray<{ readonly id: string; readonly state: "passed" | "issues" }>): Ended => ({
  _tag: "Tasks",
  tasks: ids.map((id) => TaskId.make(id)),
  ...(reviews === undefined ? {} : { reviews: reviews.map((r) => ({ id: TaskId.make(r.id), state: r.state })) }),
})
const AT = (s: number) => `2026-11-10T00:00:${String(s).padStart(2, "0")}.000Z`
const wCall = (me: FakeAgent, a: Readonly<Record<string, unknown>>, id?: string) => call(me, "wait", { reason: "r", ...a }, id)
const wOk = (me: FakeAgent, a: Readonly<Record<string, unknown>>, id?: string) => Effect.map(wCall(me, a, id), ok)
const wErr = (me: FakeAgent, a: Readonly<Record<string, unknown>>, id?: string) => Effect.map(wCall(me, a, id), err)
const wThen = <E, R>(me: FakeAgent, id: string, a: Readonly<Record<string, unknown>>, then: (t: Task) => Effect.Effect<unknown, E, R>, cid?: string) =>
  waitOk(me, id, { reason: "r", ...a }, then, cid)

const running = Effect.gen(function* () {
  const kiw = yield* project(yield* profile("p"), "kiwicd", "T")
  const [planner, other] = [yield* task(kiw, "planner"), yield* task(kiw, "other")]
  yield* change(planner.id, { status: "in_progress", running: true })
  return { kiw, planner, other, me: yield* agentOn(planner) }
})
type BoardEnv = Layer.Success<ReturnType<typeof WaitBoard>> | Scope.Scope
type RunCtx = Effect.Success<typeof running>

const tWait = <E>(name: string, fn: (ctx: RunCtx) => Effect.Effect<void, E, BoardEnv>) =>
  it.effect(name, () => Effect.flatMap(running, fn).pipe(Effect.scoped, Effect.provide(WaitBoard())))
const tAllow = <E>(name: string, fn: (ctx: RunCtx) => Effect.Effect<void, E, BoardEnv>, live = false) =>
  (live ? it.live : it.effect)(name, () =>
    Effect.flatMap(Ref.make<ReadonlyArray<CommandInput>>([]), (asked) =>
      Effect.flatMap(running, fn).pipe(Effect.scoped, Effect.provide(WaitBoard(approvalOf(asked)))),
    ),
  )

describe("Wait's rules", () => {
  it("says how a wait ended, enforces wait periods, and detects review changes", () => {
    const watched: ReadonlyArray<WaitTask> = [{ id: TaskId.make("t2"), key: "T-2", status: "in_review" }]
    for (const [ended, w, expected] of [
      [endedOn([], [{ id: "t2", state: "passed" }]), watched, "T-2's review passed (see tasks)."],
      [endedOn(["t2"], [{ id: "t2", state: "issues" }]), watched, "T-2 changed status; T-2's review found issues (see tasks)."],
      [endedOn(["t3"]), watched, "t3 changed status (see tasks)."],
      [{ _tag: "Moved", status: "done" }, [], "The task was moved to done on the board."],
      [{ _tag: "Command", code: null, output: "" }, [], "Your command was ended by a signal (see command.output)."],
      [{ _tag: "Message" }, [], "A message was sent to you; you'll read it once this call returns."],
      [{ _tag: "Stopped" }, [], "The run was stopped."],
    ] as ReadonlyArray<readonly [Ended, ReadonlyArray<WaitTask>, string]>)
      eq(note(ended, w), expected)
    deep(
      (["Timeout", "Message", "Stopped", "Resumed"] as const).map((_tag) => endedName({ _tag })),
      ["timeout", "message", "stopped", "resumed"],
    )
    deep([endedName({ _tag: "Subagent", agent: null }), endedName({ _tag: "Moved", status: "done" })], ["subagent_finished", "task_moved"])
    for (const [input, expected] of [
      [{}, 30],
      [{ seconds: 30 }, 30],
      [{ seconds: 0.1 }, 1],
      [{ tasks: 1 }, 600],
      [{ seconds: 7200, tasks: 1 }, 3600],
      [{ command: "gh pr checks 1 --watch" }, 600],
      [{ command: "gh pr checks 1 --watch", seconds: 300 }, 300],
      [{ command: "gh pr checks 1 --watch", seconds: 1800 }, 600],
      [{ command: "sleep 3500", tasks: 1, seconds: 3500 }, 600],
      [{ pullRequest: true, seconds: 1800 }, 1800],
      [{ pullRequest: true }, 600],
    ] as const)
      deep(req(input), Result.succeed(expected))
    const e = req({ command: "  ", seconds: 1800 })
    const text = Result.isFailure(e) ? e.failure : assert.fail("expected failure")
    assert.isTrue(text.includes("30 seconds at most") && text.includes("give the pull_request") && text.includes("a command that exits"), text)
    const t2 = TaskId.make("t2")
    const now = (state: "running" | "passed" | "stopped", s: number) => () => ({ status: "in_review" as const, review: { state, updated_at: AT(s) } })
    const from = (reviewAt?: string | null): ReadonlyArray<WaitTask> => [
      { id: t2, key: "T-2", status: "in_review", ...(reviewAt === undefined ? {} : { review_at: reviewAt === null ? null : Timestamp.make(reviewAt) }) },
    ]
    assert.isNull(tasksChanged(from(AT(1)), now("passed", 1)))
    assert.isNull(tasksChanged(from(AT(1)), now("running", 2)))
    deep(tasksChanged(from(AT(1)), now("passed", 3)), { _tag: "Tasks", tasks: [], reviews: [{ id: t2, state: "passed" }] })
    deep(tasksChanged(from(null), now("passed", 3)), { _tag: "Tasks", tasks: [], reviews: [{ id: t2, state: "passed" }] })
    assert.isNull(tasksChanged(from(), now("stopped", 4)))
    deep(
      tasksChanged(from(), () => null),
      { _tag: "Tasks", tasks: [t2] },
    )
  })

  it.effect("its own thread's other tool calls are activity; a subagent's end is a terminal status", () =>
    Effect.gen(function* () {
      assert.isTrue(isActivity(yield* lineOf(toolCall("x", "Bash", null))))
      for (const line of [
        toolCall("x", "mcp__huntaway__wait", null),
        toolCall("x", "Bash", "toolu_1"),
        { type: "assistant", parent_tool_use_id: null, message: { content: [{ type: "text", text: "hi" }] } },
      ])
        assert.isFalse(isActivity(yield* lineOf(line)))
      assert.isTrue(isWaitTool("mcp__huntaway__wait") && !isWaitTool("mcp__huntaway__wait_for") && !isWaitTool("mcp__other__wait"))
      assert.isTrue(isWaitTool("mcp__issue_agent__wait"), "runs from before the rename")
      for (const [ev, expected] of [
        [{ subtype: "task_notification", status: "completed" }, "completed"],
        [{ subtype: "task_notification", status: "error" }, "failed"],
        [{ subtype: "task_updated", patch: { status: "killed" } }, "stopped"],
        [{ subtype: "task_updated", patch: { status: "running" } }, null],
      ] as const)
        eq(yield* endOf(ev), expected)
    }),
  )
})

describe("Wait", () => {
  tWait(
    "waits out the period, showing as waiting, and ignores board moves",
    Effect.fnUntraced(function* ({ planner, me }) {
      const waiting = yield* waitingOn(planner.id)
      const f = yield* Effect.forkChild(call(me, "wait", { reason: " waiting for CI ", seconds: 1 }, "c1"))
      const w = (yield* waiting).agent_wait
      deep([w?.reason, w?.call_id, w?.run_id], ["waiting for CI", "c1", me.run.id])
      deep([w?.since, w?.until], ["1970-01-01T00:00:00.000Z", "1970-01-01T00:00:01.000Z"])
      yield* TestClock.adjust("999 millis")
      assert.isUndefined(f.pollUnsafe(), "not over before its deadline")
      yield* TestClock.adjust("1 milli")
      const v = ok(yield* Fiber.join(f))
      deep(pick(v, "ended", "waited_seconds"), ["timeout", 1])
      eq(v["note"], "The wait period is over. Check on what you were waiting for, and wait again if it isn't ready yet.")
      const t = yield* reload(planner.id)
      deep([t.status, t.running, t.agent_wait], ["in_progress", true, null])
      const v2 = yield* wThen(me, planner.id, { seconds: 2 }, () =>
        Effect.gen(function* () {
          yield* change(planner.id, { status: "needs_attention" })
          yield* TestClock.adjust("1 second")
          yield* change(planner.id, { status: "in_progress" })
          yield* TestClock.adjust("1 second")
        }),
      )
      const t2 = yield* reload(planner.id)
      deep([v2["ended"], t2.status, t2.agent_wait], ["timeout", "in_progress", null])
    }),
  )

  tWait(
    "ends when a message is sent (steered or queued)",
    Effect.fnUntraced(function* ({ kiw, planner, me }) {
      const runs = yield* Runs
      const v = yield* wThen(me, planner.id, { seconds: 30 }, () => runs.send(planner.id, { text: "come back", source: "user" }))
      deep(pick(v, "ended", "note"), ["message", "A message was sent to you; you'll read it once this call returns."])
      const other = yield* task(kiw, "Another")
      yield* change(other.id, { status: "in_progress", running: true })
      const quiet = yield* agentOn(other)
      yield* (yield* FileSystem.FileSystem).remove(`${quiet.dir}/input.jsonl`).pipe(Effect.orDie)
      eq((yield* wThen(quiet, other.id, { seconds: 30 }, () => runs.send(other.id, { text: "come back", source: "user" })))["ended"], "message")
    }),
  )

  tWait(
    "queued-for-after-turn leaves the wait going, and a new one too (HE-113)",
    Effect.fnUntraced(function* ({ planner, me }) {
      const runs = yield* Runs
      const waiting = yield* waitingOn(planner.id)
      const f = yield* Effect.forkChild(wCall(me, { seconds: 30 }))
      yield* waiting
      eq((yield* runs.send(planner.id, { text: "and then this", source: "user", queue: true })).queued_message, "and then this")
      yield* TestClock.adjust("29 seconds")
      assert.isUndefined(f.pollUnsafe(), "not ended by the queued message")
      yield* TestClock.adjust("1 second")
      eq(ok(yield* Fiber.join(f))["ended"], "timeout")
      const again = yield* waitingOn(planner.id)
      const g = yield* Effect.forkChild(wCall(me, { seconds: 5 }))
      yield* again
      yield* TestClock.adjust("4 seconds")
      assert.isUndefined(g.pollUnsafe(), "not ended by the queued message")
      yield* runs.send(planner.id, { text: "/compact", source: "user" })
      eq(ok(yield* Fiber.join(g))["ended"], "message")
    }),
  )

  tWait(
    "ends when the run is stopped or ends, or the task is moved",
    Effect.fnUntraced(function* ({ kiw, planner, me }) {
      const [repo, tasks] = [yield* RunRepo, yield* Tasks]
      const stopV = yield* wThen(me, planner.id, { seconds: 30 }, () =>
        Effect.andThen(repo.update(me.run.id, { stop: "requested" }), TestClock.adjust("5 seconds")),
      )
      deep(pick(stopV, "ended", "note"), ["stopped", "The run was stopped."])
      for (const status of ["done", "needs_attention"] as const) {
        const t = yield* task(kiw, `Moved to ${status}`)
        yield* change(t.id, { status: "in_progress", running: true })
        const v = yield* wThen(yield* agentOn(t), t.id, { seconds: 30 }, () => Effect.asVoid(Effect.orDie(tasks.update(t.id, { status }, Actor.user))))
        deep(pick(v, "ended", "note"), ["task_moved", `The task was moved to ${status} on the board.`])
      }
      const t = yield* task(kiw, "Ended")
      const agent = yield* agentOn(t)
      const endV = yield* wThen(agent, t.id, { seconds: 30 }, () => Effect.andThen(repo.end(agent.run.id, agent.run.created_at), TestClock.adjust("5 seconds")))
      eq(endV["ended"], "stopped")
    }),
  )

  tWait(
    "its own thread's tool calls or turn end resume a wait; subagents' calls don't; later waits still watch (HA-341)",
    Effect.fnUntraced(function* ({ planner, other, me }) {
      yield* feed(me, toolCall("sub", "Agent", null), 10)
      const v = yield* wThen(me, planner.id, { seconds: 30 }, () =>
        Effect.gen(function* () {
          yield* feed(me, toolCall("t1", "Bash", "sub"), 20)
          assert.isNotNull((yield* reload(planner.id)).agent_wait)
          yield* feed(me, toolCall("t2", "Read", null), 30)
        }),
      )
      deep([v["ended"], (yield* reload(planner.id)).agent_wait], ["resumed", null])
      const v2 = yield* wThen(me, planner.id, { seconds: 30 }, () =>
        feed(me, { type: "result", subtype: "success", is_error: false, result: "done", session_id: "s1" }, 40),
      )
      deep([v2["ended"], (yield* reload(planner.id)).agent_wait], ["resumed", null])
      eq((yield* wThen(me, planner.id, { tasks: [other.id], seconds: 1 }, () => TestClock.adjust("1 second")))["ended"], "timeout")
      eq((yield* wThen(me, planner.id, { tasks: [other.id], seconds: 600 }, () => change(other.id, { status: "in_review" })))["ended"], "tasks_changed")
    }),
  )

  tWait(
    "only a subagent's terminal status wakes its own run's wait, the first only",
    Effect.fnUntraced(function* ({ planner, other, me }) {
      yield* feed(
        me,
        {
          type: "assistant",
          message: {
            content: [
              { type: "text", text: "Starting a worker" },
              { type: "tool_use", name: "Agent", id: "child", input: {} },
            ],
          },
        },
        10,
      )
      const [otherRun, staleRun] = [yield* agentOn(other), yield* agentOn(planner)]
      const done = { type: "system", subtype: "task_notification", tool_use_id: "child", status: "completed", summary: "Ready" }
      const v = yield* wThen(me, planner.id, { seconds: 30 }, (shown) =>
        Effect.gen(function* () {
          let end = 20
          for (const event of [
            { subtype: "task_started", tool_use_id: "child" },
            { subtype: "task_progress", tool_use_id: "child", description: "Working" },
            { subtype: "task_updated", tool_use_id: "child", patch: { status: "running" } },
            { subtype: "task_notification", tool_use_id: "shell-or-internal-agent", status: "completed" },
          ]) {
            yield* feed(me, { type: "system", ...event }, (end += 10))
            deep((yield* reload(planner.id)).agent_wait, shown.agent_wait)
          }
          yield* feed(staleRun, done, 10)
          yield* feed(otherRun, done, 10)
          deep((yield* reload(planner.id)).agent_wait, shown.agent_wait)
          yield* feed(me, done, (end += 10))
          yield* feed(me, { type: "system", subtype: "task_notification", tool_use_id: "child", status: "failed" }, (end += 10))
        }),
      )
      deep(pick(v, "ended", "subagent"), ["subagent_finished", { status: "completed", summary: "Ready", task_id: null, tool_use_id: "child" }])
      assert.isNull((yield* reload(planner.id)).agent_wait)
    }),
  )

  tWait(
    "a subagent's completion is kept until a retried wait returns",
    Effect.fnUntraced(function* ({ planner, me }) {
      yield* feed(me, { type: "assistant", message: { content: [{ type: "tool_use", name: "Task", id: "child", input: {} }] } }, 10)
      yield* feed(me, { type: "system", subtype: "task_started", tool_use_id: "child", task_id: "background" }, 20)
      const at0 = (yield* reload(planner.id)).created_at
      yield* change(planner.id, { agent_wait: { reason: null, since: at0, until: at0, tasks: [], call_id: "c1", run_id: me.run.id } })
      yield* feed(me, { type: "system", subtype: "task_notification", task_id: "background", status: "completed", summary: "Report" }, 30)
      assert.isDefined((yield* reload(planner.id)).agent_wait?.subagent_finished)
      const v = yield* wOk(me, { seconds: 30 }, "c1")
      deep(pick(v, "ended", "note"), ["subagent_finished", "A subagent finished (see subagent)."])
      deep(v["subagent"], { status: "completed", summary: "Report", task_id: "background", tool_use_id: "child" })
      eq((yield* wThen(me, planner.id, { seconds: 1 }, () => TestClock.adjust("1 second"), "c2"))["ended"], "timeout")
    }),
  )
})

describe("a wait's command", () => {
  tAllow(
    "ends on exit with code, tail output, and task TMPDIR",
    Effect.fnUntraced(function* ({ kiw, planner, me }) {
      const [repo, fs] = [yield* repoOf(kiw), yield* FileSystem.FileSystem]
      let v = yield* wOk(me, { command: "touch here; echo ready; echo oops >&2; exit 3", seconds: 60 })
      deep(pick(v, "ended", "command"), ["command_exited", { exit_code: 3, output: "ready\noops\n" }])
      deep([yield* fs.exists(`${repo}/here`).pipe(Effect.orDie), (yield* reload(planner.id)).agent_wait], [true, null])
      v = yield* wOk(me, { command: "head -c 10000 /dev/zero | tr '\\0' x; echo; echo end", seconds: 60 })
      const output = String(at(v, "command", "output"))
      eq(at(v, "command", "exit_code"), 0)
      assert.isTrue(output.startsWith("… [6005 bytes before this]\n") && output.endsWith("xx\nend\n"), output)
      const tmp = yield* (yield* TaskTmp).ensure(yield* reload(planner.id))
      assert.isNotNull(tmp)
      yield* fs.writeFileString(`${tmp}/ready`, "").pipe(Effect.orDie)
      v = yield* wOk(me, { command: 'echo "$TMPDIR"; until test -f "$TMPDIR/ready"; do sleep 0.05; done', seconds: 30 })
      deep(v["command"], { exit_code: 0, output: `${tmp}\n` })
    }),
  )

  tAllow(
    "is stopped with everything it started when the wait ends otherwise",
    Effect.fnUntraced(function* ({ kiw, me }) {
      const repo = yield* repoOf(kiw)
      const v = yield* wOk(me, { command: "sleep 30 & echo $! > pid; echo still waiting; sleep 30", seconds: 1 })
      deep(pick(v, "ended", "command"), ["timeout", { stopped: true, output: "still waiting\n" }])
      const pid = (yield* (yield* FileSystem.FileSystem).readFileString(`${repo}/pid`).pipe(Effect.orDie)).trim()
      eq((yield* (yield* Proc).run("tail", ["-s", "0.01", "--pid", pid, "-f", "/dev/null"], { timeout: "10 seconds" }).pipe(Effect.orDie)).code, 0)
    }),
    true,
  )

  it.live("is stopped when the server goes without cleaning up", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const dir = yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-test-" })
      const go = yield* Deferred.make<void>()
      const handle = yield* (yield* ChildProcessSpawner.ChildProcessSpawner).spawn(
        ChildProcess.make("bash", ["-c", LAUNCH, "issue-agent-wait", "sleep 30 & echo $! > pid; echo started; wait"], {
          cwd: dir,
          stdin: Stream.fromEffect(Deferred.await(go)).pipe(Stream.drain),
          stdout: "pipe",
          stderr: "ignore",
        }),
      )
      yield* Fiber.join(
        yield* handle.stdout.pipe(
          Stream.decodeText(),
          Stream.takeUntil((s) => s.includes("started")),
          Stream.runDrain,
          Effect.forkChild,
        ),
      )
      const pid = (yield* fs.readFileString(`${dir}/pid`)).trim()
      yield* Deferred.succeed(go, undefined)
      yield* handle.exitCode.pipe(Effect.ignore)
      const gone = yield* (yield* Proc).run("tail", ["-s", "0.01", "--pid", pid, "-f", "/dev/null"], { timeout: "10 seconds" })
      eq(gone.code, 0, "the command's background process is still running")
    }).pipe(Effect.scoped, Effect.provide(WaitBoard())),
  )
})

const BIN = decodeURIComponent(new URL("../../bin/huntaway", import.meta.url).pathname)
const allowedOnGitHub = <A, E, R>(state: FakeGitHubState, body: Effect.Effect<A, E, R>, overrides: Partial<ServerConfigShape> = {}) =>
  Effect.gen(function* () {
    const fake = yield* fakeGitHub(state)
    const asked = yield* Ref.make<ReadonlyArray<CommandInput>>([])
    const out = yield* body.pipe(Effect.scoped, Effect.provide(WaitBoard(approvalOf(asked), { ghBin: fake.bin, exe: BIN, ...overrides })))
    return { out, calls: yield* fake.calls }
  }).pipe(Effect.provide(NodeServices.layer))
const accountOf = (profileId: string, account: string) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => sql`UPDATE profiles SET github_account = ${account} WHERE id = ${profileId}`).pipe(Effect.orDie)

describe("a wait's command and GitHub", () => {
  it.effect("its gh acts as the task's GitHub account, and refuses to run as another", () =>
    Effect.gen(function* () {
      const { out, calls } = yield* allowedOnGitHub(
        {
          accounts: [
            { host: "github.com", login: "me", token: "tok-me" },
            { host: "github.com", login: "other", token: "tok-other", active: true },
          ],
          repos: { "o/r": { pulls: [{ number: 1, title: "The change", body: "", state: "OPEN", head: "x", base: "main" }] } },
        },
        Effect.gen(function* () {
          const { planner, me } = yield* running
          yield* accountOf(planner.profile_id, "me")
          return yield* wOk(me, { command: "gh pr view 1 --repo o/r --json title --jq .title", seconds: 60 })
        }),
      )
      deep(out["command"], { exit_code: 0, output: "The change\n" })
      const view = calls.find((c) => c.args[0] === "pr" && !c.args.includes("--help"))
      deep([view?.as, view?.envToken], ["me", false])
      const { out: out2 } = yield* allowedOnGitHub(
        { accounts: [{ host: "github.com", login: "other", token: "tok-other", active: true }] },
        Effect.gen(function* () {
          const { kiw, planner, me } = yield* running
          yield* accountOf(planner.profile_id, "not-signed-in-ia123")
          const why = yield* wErr(me, { command: "touch ran", seconds: 60 })
          const repo = yield* repoOf(kiw)
          return { why, ran: yield* (yield* FileSystem.FileSystem).exists(`${repo}/ran`).pipe(Effect.orDie), wait: (yield* reload(planner.id)).agent_wait }
        }),
      )
      inc(out2.why, "not-signed-in-ia123")
      deep([out2.ran, out2.wait], [false, null])
    }),
  )
})

const tPr = <E>(
  name: string,
  state: FakeGitHubState,
  fn: (fake: FakeGitHub, board: { readonly planner: Task; readonly me: FakeAgent }) => Effect.Effect<void, E, BoardEnv>,
) =>
  it.live(name, () =>
    Effect.gen(function* () {
      const fake = yield* fakeGitHub(state)
      const asked = yield* Ref.make<ReadonlyArray<CommandInput>>([])
      yield* Effect.gen(function* () {
        const { kiw, planner, me } = yield* running
        yield* onGitHub(kiw)
        yield* fn(fake, { planner, me })
      }).pipe(Effect.provideService(PrPoll, "10 millis"), Effect.scoped, Effect.provide(WaitBoard(approvalOf(asked), { ghBin: fake.bin })))
    }).pipe(Effect.provide(NodeServices.layer)),
  )

const setPull = (fake: FakeGitHub, opts: Parameters<typeof pull7>[0]) => fake.update((s) => ({ ...s, repos: { "o/r": { pulls: [pull7(opts)] } } }))
const reads = (fake: FakeGitHub) => Effect.map(fake.calls, (calls) => calls.filter((c) => c.args[0] === "api" && c.args[1] === "graphql"))
const prNews = (v: Readonly<Record<string, unknown>>) =>
  Effect.gen(function* () {
    const news = newsOf(v["pull_request"]) ?? assert.fail(`no news: ${yield* toJson(v)}`)
    return { events: news.events, authors: (news.comments ?? []).map((c) => c.author), news }
  })
const prWait = (me: FakeAgent, a: Readonly<Record<string, unknown>> = {}, id?: string) => wOk(me, { pull_request: "7", seconds: 30, ...a }, id)
const prWaitNews = (me: FakeAgent, a: Readonly<Record<string, unknown>> = {}, id?: string) => Effect.flatMap(prWait(me, a, id), prNews)

const pendingCheck = { name: "test", state: "IN_PROGRESS", bucket: "pending", required: true }
const failingCheck = { name: "test", state: "FAILURE", bucket: "fail", required: true, link: "https://github.com/o/r/actions/runs/0" }
const by = (id: string, author: string, body: string) => ({ id, author, body, createdAt: `2026-10-31T00:00:${id}Z` })
const storedPrWait = (runId: RunId, callId: string, reason: string | null, news?: unknown): AgentWait => ({
  reason,
  since: Timestamp.make(AT(0)),
  until: Timestamp.make("2099-01-01T00:00:00.000Z"),
  tasks: [],
  call_id: callId,
  run_id: runId,
  pull_request: { url: "https://github.com/o/r/pull/7", repo: "o/r", number: 7, events: [...EVENTS], ...(news === undefined ? {} : { news }) },
})

describe("a wait on a pull request", () => {
  tPr(
    "ends on news about its pull request",
    github([pull7({ checks: [pendingCheck], comments: [by("01", "alice", "old")] })]),
    Effect.fnUntraced(function* (fake, { planner, me }) {
      const shown = yield* Ref.make<Task | null>(null)
      const v = ok(
        yield* waitThen(me, planner.id, { reason: "r", pull_request: "7", seconds: 30 }, (t) =>
          Effect.andThen(
            Ref.set(shown, t),
            setPull(fake, { checks: [failingCheck], comments: [by("01", "alice", "old"), by("02", "me", "mine"), by("03", "bob", "Looks off")] }),
          ),
        ),
      )
      const { events, authors, news } = yield* prNews(v)
      deep(
        [v["ended"], events, authors, news.checks?.failed[0]?.url],
        ["pull_request", ["checks_failed", "comments"], ["bob"], "https://github.com/o/r/actions/runs/0"],
      )
      eq(v["note"], "Pull request #7: checks failed (test); 1 new comment or review from bob (see pull_request).")
      const pr = (yield* Ref.get(shown))?.agent_wait?.pull_request
      deep([pr?.url, pr?.repo, pr?.number, pr?.news], ["https://github.com/o/r/pull/7", "o/r", 7, undefined])
      assert.isNull((yield* reload(planner.id)).agent_wait)
      const all = yield* reads(fake)
      assert.isTrue(all.length >= 2 && all.every((c) => c.as === "me"))
      eq((yield* prWait(me, { seconds: 1 }))["ended"], "timeout")
      yield* setPull(fake, { checks: [failingCheck], comments: [by("01", "alice", "old"), by("03", "bob", "Looks off"), by("04", "carol", "Approve?")] })
      const next = yield* prWaitNews(me)
      deep([next.events, next.authors], [["comments"], ["carol"]])
      yield* setPull(fake, { state: "MERGED" })
      deep((yield* prWaitNews(me, { pull_request_events: [] })).events, ["merged"])
    }),
  )

  tPr(
    "a wait on checks ends when its pull request conflicts and none will run (HA-287)",
    github([pull7({ mergeable: "CONFLICTING" })]),
    Effect.fnUntraced(function* (fake, { me }) {
      const first = yield* prWaitNews(me)
      deep([first.events, first.news.mergeable], [["conflicts"], "conflicting"])
      deep((yield* prWaitNews(me)).events, ["conflicts"])
      yield* setPull(fake, { mergeable: "CONFLICTING", checks: [pendingCheck] })
      eq((yield* prWait(me, { seconds: 1 }))["ended"], "timeout")
    }),
  )

  tPr(
    "a pull request that can't be read doesn't start the wait",
    github([pull7({ unreadable: "Could not resolve to a Repository with the name 'o/r'." })]),
    Effect.fnUntraced(function* (_fake, { planner, me }) {
      eq(
        yield* wErr(me, { pull_request: "7", seconds: 30 }),
        "The wait didn't start: o/r#7 couldn't be read: Could not resolve to a Repository with the name 'o/r'.",
      )
      assert.isNull((yield* reload(planner.id)).agent_wait)
      yield* setOrigin(planner, "git@github-work:o/r.git")
      const e = yield* wErr(me, { pull_request: "7", seconds: 30 })
      assert.isTrue(
        e.startsWith("The wait didn't start: github-work/o/r#7 couldn't be read: ") &&
          e.endsWith(" (if github-work isn't a GitHub host, give the pull request's URL)"),
        e,
      )
    }),
  )

  tPr(
    "its pull request is read as the task's GitHub account only",
    {
      accounts: [
        { host: "github.com", login: "me-personal", token: "tok-p", active: true },
        { host: "github.com", login: "me-work", token: "tok-w" },
      ],
      repos: { "o/r": { pulls: [pull7()] } },
    },
    Effect.fnUntraced(function* (fake, { planner, me }) {
      const url = "https://github.com/work-org/secret/pull/7"
      yield* accountOf(planner.profile_id, "me-personal")
      inc(yield* wErr(me, { pull_request: url, seconds: 30 }), "couldn't be read: Could not resolve")
      deep(
        (yield* reads(fake)).map((c) => c.as),
        ["me-personal"],
      )
      yield* accountOf(planner.profile_id, "ghe.acme.com/me")
      inc(yield* wErr(me, { pull_request: url }), "is on github.com, but this task's GitHub account ghe.acme.com/me is on ghe.acme.com")
      eq((yield* reads(fake)).length, 1)
      yield* accountOf(planner.profile_id, "me-work")
      eq((yield* prWait(me, { seconds: 1 }))["ended"], "timeout")
      const asWork = (yield* reads(fake)).slice(1)
      assert.isTrue(asWork.length >= 2 && asWork.every((c) => c.as === "me-work"), asWork.map((c) => c.as).join())
    }),
  )

  tPr(
    "a pull request wait carried on after a restart keeps what was seen",
    github([pull7({ comments: [by("01", "alice", "old")] })]),
    Effect.fnUntraced(function* (fake, { planner, me }) {
      eq((yield* prWait(me, { seconds: 1 }))["ended"], "timeout")
      yield* change(planner.id, { agent_wait: storedPrWait(me.run.id, "c2", "waiting for review") })
      yield* setPull(fake, { comments: [by("01", "alice", "old"), by("02", "bob", "new")] })
      deep((yield* prNews(yield* wOk(me, { seconds: 30 }, "c2"))).authors, ["bob"])
      const before = (yield* reads(fake)).length
      const news = { events: ["closed"], number: 7 }
      yield* change(planner.id, { agent_wait: storedPrWait(me.run.id, "c3", "waiting for review", news) })
      const again = yield* wOk(me, { seconds: 30 }, "c3")
      deep([again["ended"], again["pull_request"], (yield* reads(fake)).length], ["pull_request", news, before])
    }),
  )

  tPr(
    "news that doesn't reach the agent is reported again",
    github([pull7({ checks: [failingCheck] })]),
    Effect.fnUntraced(function* (_fake, { planner, me }) {
      const prWatch = yield* PrWatch
      const now = yield* reload(planner.id)
      const reader = yield* prWatch.readerOf(now, { host: "github.com", owner: "o", name: "r", number: 7 })
      const news = yield* prWatch.poll(planner.id, "c1", [...EVENTS], reader).pipe(Effect.orDie)
      assert.isNotNull(news)
      yield* change(planner.id, { agent_wait: storedPrWait(me.run.id, "c1", null, news ?? undefined) })
      yield* (yield* RunRepo).update(me.run.id, { stop: "requested" })
      eq((yield* wOk(me, { seconds: 30 }, "c1"))["ended"], "stopped")
      const next = yield* agentOn(now)
      deep((yield* prWaitNews(next)).events, ["checks_failed"])
      eq((yield* prWait(next, { seconds: 1 }))["ended"], "timeout")
    }),
  )

  tPr(
    "a pull request that stops being readable ends the wait",
    github([pull7()]),
    Effect.fnUntraced(function* (fake, { planner, me }) {
      const v = yield* wThen(me, planner.id, { pull_request: "7", seconds: 30 }, () => setPull(fake, { unreadable: "HTTP 502: Bad Gateway" }))
      deep([(yield* prNews(v)).events, (yield* reads(fake)).length], [["unreadable"], 1 + GIVE_UP])
      eq(v["note"], "o/r#7 couldn't be read 5 times in a row: HTTP 502: Bad Gateway. Check it yourself (pr_view), and wait on it again once it can be read.")
    }),
  )
})
