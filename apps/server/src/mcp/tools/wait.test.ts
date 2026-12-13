import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Ref, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { CallId, Timestamp } from "@huntaway/contracts"
import { fakeGitHub, git } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { failedCheck, github, onGitHub, pull7 } from "../../github/tests/pullRequests.ts"
import { Actor } from "../../platform/Changes.ts"
import { toJson } from "../../platform/columns.ts"
import { BackgroundWork } from "../../runs/BackgroundWork.ts"
import { RunDir } from "../../runs/RunDir.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { McpServers } from "../McpServers.ts"
import { controlCallId, ToolCalls } from "../ToolCalls.ts"
import type { CommandAnswer, CommandApproval, CommandInput } from "../wait/CommandApproval.ts"
import { COMMAND_STOPPED } from "../wait/ended.ts"
import { agentOn, at, call, deep, eq, err, inc, ok, pick, profile, project, task } from "./tests/board.ts"
import { approvalOf, change, feed, reload, repoOf, review, ServerAgain, WaitBoard, waitingOn, waitOk } from "./tests/wait.ts"
import { BACKGROUND_NOT_WAITING, BACKGROUND_WAITING } from "./wait.ts"

const kiwi = Effect.gen(function* () {
  const kiw = yield* project(yield* profile("personal"), "kiwicd", "KIW")
  const [planner, worker] = [yield* task(kiw, "Plan"), yield* task(kiw, "Build")]
  return { kiw, planner, worker, me: yield* agentOn(planner) }
})
type BoardEnv = Layer.Success<ReturnType<typeof WaitBoard>> | Scope.Scope
type KiwiCtx = Effect.Success<typeof kiwi>
const tKiwi = <E>(name: string, fn: (ctx: KiwiCtx) => Effect.Effect<void, E, BoardEnv>) =>
  it.effect(name, () => Effect.flatMap(kiwi, fn).pipe(Effect.scoped, Effect.provide(WaitBoard())))
const tAsked = <E>(
  name: string,
  fn: (ctx: KiwiCtx, asked: Ref.Ref<ReadonlyArray<CommandInput>>) => Effect.Effect<void, E, BoardEnv>,
  opts: { live?: boolean; answer?: (input: CommandInput) => CommandAnswer } = {},
) =>
  (opts.live ? it.live : it.effect)(name, () =>
    Effect.flatMap(Ref.make<ReadonlyArray<CommandInput>>([]), (asked) =>
      Effect.flatMap(kiwi, (ctx) => fn(ctx, asked)).pipe(Effect.scoped, Effect.provide(WaitBoard(approvalOf(asked, opts.answer)))),
    ),
  )

const AnObject = Schema.Record(Schema.String, Schema.Unknown)
const first = (v: Readonly<Record<string, unknown>>): Readonly<Record<string, unknown>> => {
  const t = Array.isArray(v["tasks"]) ? v["tasks"][0] : undefined
  return Schema.is(AnObject)(t) ? t : assert.fail("no task in the result")
}
const T0 = "2026-11-10T04:12:35.000Z"
const onServer = <A, E, R>(body: Effect.Effect<A, E, R>, approval?: Layer.Layer<CommandApproval>) =>
  body.pipe(Effect.scoped, Effect.provide(ServerAgain(approval)))
const startCutShort = (me: FakeAgent, plannerId: string, args: unknown, id: string, approval?: Layer.Layer<CommandApproval>) =>
  onServer(
    Effect.gen(function* () {
      const w = yield* waitingOn(plannerId)
      yield* Effect.forkChild(call(me, "wait", args, id))
      yield* w
    }),
    approval,
  )
const allowButTrue = (input: CommandInput): CommandAnswer => (input.command === "true" ? { allowed: false, message: null } : { allowed: true })

describe("wait", () => {
  it.effect("is listed where the old server listed it, with its arguments and the bounds of seconds", () =>
    Effect.gen(function* () {
      const servers = yield* McpServers
      const tools = yield* servers.tools("huntaway", "thread")
      deep(
        tools.slice(0, 6).map((t) => t.name),
        ["request_user_input", "finish_work", "wait", "background_wait", "list_projects", "list_tasks"],
      )
      const assistant = yield* servers.tools("huntaway", "assistant")
      deep(
        assistant.slice(0, 8).map((t) => t.name),
        ["request_user_input", "finish_work", "request_connection", "track_work", "untrack_work", "list_tracked_work", "wait", "background_wait"],
      )
      const wait = tools.find((t) => t.name === "wait")
      deep(Object.keys(Object(at(wait?.inputSchema, "properties"))), "reason seconds tasks last_seen pull_request pull_request_events command".split(" "))
      deep(pick(wait?.inputSchema, "required", "properties.seconds.minimum", "properties.seconds.maximum"), [["reason"], 1, 3600])
      const reviewers = new Set((yield* servers.tools("huntaway", "review")).map((t) => t.name))
      assert.isTrue(reviewers.has("wait") && reviewers.has("background_wait"))
    }).pipe(Effect.provide(WaitBoard())),
  )

  tKiwi(
    "an agent waits for tasks and their reviews",
    Effect.fnUntraced(function* ({ planner, worker, me }) {
      inc(err(yield* call(me, "wait", { reason: "r", tasks: ["KIW-9"] })), "task KIW-9 not found on this host")
      let v = yield* waitOk(
        me,
        planner.id,
        { reason: "waiting on KIW-2", tasks: ["KIW-2"], seconds: 60 },
        (shown) => {
          deep(
            shown.agent_wait?.tasks.map((t) => [t.key, t.status]),
            [["KIW-2", "todo"]],
          )
          return Effect.flatMap(Tasks, (tasks) => tasks.update(worker.id, { status: "in_review" }, Actor.user))
        },
        "c1",
      )
      deep(pick(v, "ended", "note"), ["tasks_changed", "KIW-2 changed status (see tasks)."])
      deep([...pick(first(v), "key", "status"), (yield* reload(planner.id)).agent_wait], ["KIW-2", "in_review", null])

      yield* change(worker.id, { status: "in_review", review: review(worker.id, "running", T0) })
      const waitFor = <R>(id: string, seconds: number, then: Effect.Effect<void, never, R>) =>
        waitOk(me, planner.id, { reason: "waiting for KIW-2 to be reviewed", tasks: ["KIW-2"], seconds }, () => then, id)
      for (const [n, ending] of (["passed", "issues"] as const).entries()) {
        v = yield* waitFor(`r${n}`, 30, change(worker.id, { review: review(worker.id, ending, `2026-11-10T04:2${n}:00.000Z`) }))
        deep(pick(v, "ended", "note"), ["tasks_changed", `KIW-2's review ${ending === "passed" ? "passed" : "found issues"} (see tasks).`])
        deep(pick(first(v), "key", "status", "review"), ["KIW-2", "in_review", { state: ending }])
        yield* change(worker.id, { review: review(worker.id, "running", `2026-11-10T04:3${n}:00.000Z`) })
      }
      yield* change(worker.id, { review: review(worker.id, "passed", "2026-11-10T04:40:00.000Z") })
      eq((yield* waitFor("r2", 1, TestClock.adjust("1 second")))["ended"], "timeout")
      v = yield* waitFor(
        "r3",
        30,
        Effect.andThen(
          change(worker.id, { review: review(worker.id, "running", "2026-11-10T05:00:00.000Z") }),
          change(worker.id, { review: review(worker.id, "passed", "2026-11-10T05:10:00.000Z") }),
        ),
      )
      eq(v["note"], "KIW-2's review passed (see tasks).")
    }),
  )

  tKiwi(
    "a wait on a task starts from the status and review the agent last saw",
    Effect.fnUntraced(function* ({ planner, worker, me }) {
      yield* change(worker.id, { status: "in_review" })
      const lastSeen = (seen: unknown, seconds = 30, tasks: ReadonlyArray<string> = ["KIW-2"]) =>
        call(me, "wait", { reason: "r", tasks, last_seen: { "KIW-2": seen }, seconds })
      let v = ok(yield* lastSeen("in_progress"))
      deep([...pick(v, "ended", "note"), first(v)["status"]], ["tasks_changed", "KIW-2 changed status (see tasks).", "in_review"])
      eq(
        (yield* waitOk(me, planner.id, { reason: "r", tasks: [worker.id], last_seen: { "KIW-2": "in_review" }, seconds: 0.5 }, () =>
          TestClock.adjust("1 second"),
        ))["ended"],
        "timeout",
      )
      inc(err(yield* call(me, "wait", { reason: "r", tasks: ["KIW-2"], last_seen: { "KIW-1": "todo" } })), "last_seen has KIW-1, which isn't in tasks")
      for (const bad of [{ "KIW-2": "finished" }, ["in_progress"], { "KIW-2": { status: "in_review", review: "done" } }]) {
        inc(err(yield* call(me, "wait", { reason: "r", tasks: ["KIW-2"], last_seen: bad, seconds: 30 })), "wait's arguments don't fit its schema")
      }
      assert.isNull((yield* reload(planner.id)).agent_wait)

      yield* change(worker.id, { status: "in_review", review: review(worker.id, "running", T0) })
      yield* change(worker.id, { review: review(worker.id, "passed", "2026-11-10T04:20:00.000Z") })
      v = ok(yield* lastSeen({ status: "in_review", review: "running" }))
      deep([...pick(v, "ended", "note"), at(first(v), "review", "state")], ["tasks_changed", "KIW-2's review passed (see tasks).", "passed"])
      eq(ok(yield* lastSeen({ status: "in_review", review: null }))["note"], "KIW-2's review passed (see tasks).")
      for (const seen of ["in_review", { status: "in_review", review: "passed" }, { review: "passed" }]) {
        const res = yield* waitOk(me, planner.id, { reason: "r", tasks: ["KIW-2"], last_seen: { "KIW-2": seen }, seconds: 0.3 }, () =>
          TestClock.adjust("1 second"),
        )
        eq(res["ended"], "timeout", yield* toJson(seen))
      }
      eq(ok(yield* lastSeen({ status: "in_progress", review: "passed" }))["note"], "KIW-2 changed status (see tasks).")
    }),
  )

  tKiwi(
    "another call or a subagent's completion ends its wait",
    Effect.fnUntraced(function* ({ kiw, planner, me }) {
      const e = err(yield* call(me, "wait", { reason: "r", seconds: 600 }))
      assert.isTrue(e.startsWith("The wait didn't start") && e.includes("30 seconds at most"), e)
      assert.isNull((yield* reload(planner.id)).agent_wait)
      const v = yield* waitOk(me, planner.id, { reason: "r", seconds: 30 }, () => Effect.map(call(me, "get_task", { task_id: "KIW-1" }), ok), "c1")
      deep(pick(v, "ended", "note"), ["resumed", "The wait ended because you carried on with other work (another tool call)."])
      assert.isNull((yield* reload(planner.id)).agent_wait)

      const endings = [
        { type: "system", subtype: "task_notification", tool_use_id: "child", task_id: "background", status: "completed", summary: "Child report" },
        { type: "system", subtype: "task_updated", tool_use_id: "child", patch: { status: "failed" } },
      ]
      for (const [n, ending] of endings.entries()) {
        const p2 = yield* task(kiw, `Plan ${n}`)
        const a = yield* agentOn(p2)
        yield* feed(
          a,
          {
            type: "assistant",
            message: { content: [{ type: "tool_use", id: "child", name: "Agent", input: { description: "Inspect config", run_in_background: true } }] },
          },
          10,
        )
        const wv = yield* waitOk(a, p2.id, { reason: "waiting for child", seconds: 1 }, () => feed(a, ending, 20))
        deep(pick(wv, "ended", "subagent.tool_use_id", "note"), ["subagent_finished", "child", "A subagent finished (see subagent)."])
        deep([(yield* reload(p2.id)).agent_wait, (yield* a.row).saw_result], [null, false])
      }
    }),
  )

  tAsked(
    "a wait's command is approved like a Bash call",
    Effect.fnUntraced(function* ({ kiw, planner, me }, asked) {
      const repo = yield* repoOf(kiw)
      const v = ok(yield* call(me, "wait", { reason: "waiting for the build", command: "pwd; exit 1", seconds: 60 }))
      deep(yield* Ref.get(asked), [{ command: "pwd; exit 1", cwd: repo, description: "Run while waiting: waiting for the build" }])
      deep(pick(v, "ended", "note"), ["command_exited", "Your command exited with code 1 (see command.output)."])
      deep(v["command"], { exit_code: 1, output: `${repo}\n` })
      eq(err(yield* call(me, "wait", { reason: "r", command: "true" })), "The command wasn't approved, so the wait didn't start: denied")
      assert.isNull((yield* reload(planner.id)).agent_wait)
    }),
    { answer: allowButTrue },
  )

  tAsked(
    "a wait's command still running at the end of the wait is stopped, and its output so far returned",
    Effect.fnUntraced(function* ({ kiw, me }) {
      yield* repoOf(kiw)
      const v = ok(yield* call(me, "wait", { reason: "r", command: "echo not yet; sleep 30", seconds: 1 }))
      deep(pick(v, "ended", "command"), ["timeout", { stopped: true, output: "not yet\n" }])
      assert.isTrue(String(v["note"]).endsWith(` ${COMMAND_STOPPED}`), String(v["note"]))
    }),
    { live: true },
  )

  tAsked(
    "a wait's command runs unasked when the agent's reviewer approved the call",
    Effect.fnUntraced(function* ({ kiw, planner }, asked) {
      const repo = yield* repoOf(kiw)
      const launched = (mode: string, allowedTools: string) =>
        Effect.gen(function* () {
          const me = yield* agentOn(planner)
          yield* (yield* RunDir)
            .writeSpec(me.run.id, {
              args: ["-p", "--permission-mode", mode, "--allowedTools", allowedTools, "mcp__gh__pr_view", "--add-dir", "/a"],
              config_dir: null,
              cwd: repo,
            })
            .pipe(Effect.orDie)
          return me
        })
      let me = yield* launched("auto", "mcp__huntaway__get_task")
      const v = ok(yield* call(me, "wait", { reason: "waiting for CI", command: "exit 3" }))
      deep([...pick(v, "ended", "command.exit_code"), yield* Ref.get(asked)], ["command_exited", 3, []])
      for (const [mode, allowedTools] of [
        ["auto", "mcp__huntaway"],
        ["auto", "mcp__issue_agent"],
        ["default", "mcp__issue_agent"],
      ] as const) {
        me = yield* launched(mode, allowedTools)
        ok(yield* call(me, "wait", { reason: "waiting for CI", command: "exit 3" }))
      }
      eq((yield* Ref.get(asked)).length, 3)
    }),
  )

  it.effect("an agent waits on its pull request", () =>
    Effect.flatMap(fakeGitHub(github([pull7({ checks: [failedCheck("server", 11)] })])), (fake) =>
      Effect.gen(function* () {
        const { kiw, planner, me } = yield* kiwi
        const repo = yield* onGitHub(kiw)
        const timedOut = (args: Readonly<Record<string, unknown>>) =>
          waitOk(me, planner.id, { reason: "r", seconds: 1, ...args }, () => TestClock.adjust("1 second"))

        let v = ok(yield* call(me, "wait", { reason: "waiting for CI", pull_request: "7" }))
        deep(pick(v, "ended", "note"), ["pull_request", "Pull request #7: checks failed (Tests / server) (see pull_request)."])
        deep(at(v, "pull_request", "events"), ["checks_failed"])
        assert.isTrue((yield* toJson(at(v, "pull_request", "checks", "failed"))).startsWith('[{"conclusion":"failure","name":"Tests / server"'))

        v = yield* timedOut({ reason: "waiting for review", pull_request: "https://github.com/o/r/pull/7" })
        deep(
          [...pick(v, "ended", "pull_request.checks.outcome", "pull_request.number"), typeof at(v, "pull_request", "read_at")],
          ["timeout", "failed", 7, "string"],
        )
        assert.isUndefined((yield* timedOut({ pull_request: " " }))["pull_request"])

        for (const [args, why] of [
          [{ pull_request: 7, pull_request_events: ["reviews"] }, "pull_request_events"],
          [{ pull_request: "the PR" }, "the PR isn't a pull request"],
          [{ pull_request: 7.5 }, "7.5 isn't a pull request"],
        ] as const)
          inc(err(yield* call(me, "wait", { reason: "r", ...args })), why)
        for (const given of [7.0, "7.0"]) deep(pick(yield* timedOut({ pull_request: given }), "ended", "pull_request.number"), ["timeout", 7], String(given))

        yield* fake.update((s) => ({ ...s, repos: { "o/r": { pulls: [pull7({ headOid: "a2", mergeable: "CONFLICTING" })] } } }))
        v = ok(yield* call(me, "wait", { reason: "r", pull_request: 7, pull_request_events: ["comments"], seconds: 5 }))
        deep(pick(v, "ended", "pull_request.events"), ["pull_request", ["conflicts"]])

        yield* git(repo, ["remote", "set-url", "origin", "git@github-work:o/r.git"])
        const sql = yield* SqlClient.SqlClient
        yield* sql`UPDATE profiles SET github_account = 'me' WHERE id = ${planner.profile_id}`.pipe(Effect.orDie)
        inc(
          err(yield* call(me, "wait", { reason: "r", pull_request: 7 })),
          "this task's repository is pushed to github-work, but its GitHub account me is on github.com: give the pull request's URL",
        )
        eq((yield* sql<{ n: number }>`SELECT COUNT(*) AS n FROM pr_watches WHERE task_id = ${planner.id}`.pipe(Effect.orDie))[0]?.n, 1)
        yield* sql`DELETE FROM tasks WHERE id = ${planner.id}`.pipe(Effect.orDie)
        eq((yield* sql<{ n: number }>`SELECT COUNT(*) AS n FROM pr_watches`.pipe(Effect.orDie))[0]?.n, 0)
      }).pipe(Effect.scoped, Effect.provide(WaitBoard(undefined, { ghBin: fake.bin }))),
    ).pipe(Effect.provide(NodeServices.layer)),
  )

  tKiwi(
    "a restart picks the stored wait up, carries it on over control, and cancel ends it unanswered",
    Effect.fnUntraced(function* ({ planner, worker, me }) {
      const args = { reason: "r", tasks: ["KIW-2"], seconds: 60 }
      yield* startCutShort(me, planner.id, args, "c1")
      eq((yield* reload(planner.id)).agent_wait?.call_id, "c1")
      yield* TestClock.adjust("50 seconds")
      yield* onServer(
        Effect.gen(function* () {
          const f = yield* Effect.forkChild(call(me, "wait", args, "c1"))
          yield* TestClock.adjust("10 seconds")
          eq(ok(yield* Fiber.join(f))["ended"], "timeout")
        }),
      )
      assert.isNull((yield* reload(planner.id)).agent_wait)

      yield* startCutShort(me, planner.id, args, "c2")
      yield* change(worker.id, { status: "done" })
      deep(pick(ok(yield* onServer(call(me, "wait", args, "c2"))), "ended", "note"), ["tasks_changed", "KIW-2 changed status (see tasks)."])

      const [sql, calls] = [yield* SqlClient.SqlClient, yield* ToolCalls]
      const id = controlCallId(me.run.id, "w1")
      const saved = yield* toJson({ request_id: "w1", rpc_id: 21, arguments: { seconds: 20, reason: "CI" } })
      yield* sql`INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, created_at) VALUES (${id}, ${me.run.id}, ${planner.id}, 'wait', ${saved}, 'executing', '2026-11-06T00:00:00Z')`.pipe(
        Effect.orDie,
      )
      yield* change(planner.id, {
        agent_wait: {
          reason: "CI",
          since: Timestamp.make("1970-01-01T00:00:00.000Z"),
          until: Timestamp.make("1970-01-01T00:01:00.600Z"),
          tasks: [],
          call_id: id,
          run_id: me.run.id,
        },
      })
      yield* calls.resume
      const f = yield* Effect.forkChild(
        calls.call({
          call_id: id,
          run: me.run.id,
          server: "huntaway",
          tool: "wait",
          args: { seconds: 20, reason: "CI" },
          answer: { request_id: "w1", rpc_id: 21 },
        }),
      )
      yield* TestClock.adjust("600 millis")
      eq(ok(yield* Fiber.join(f))["ended"], "timeout")
      const answers = (yield* me.input).filter((l) => at(l, "response", "request_id") === "w1")
      deep([answers.length, at(answers[0], "response", "response", "mcp_response", "id"), (yield* reload(planner.id)).agent_wait], [1, 21, null])

      const id2 = controlCallId(me.run.id, "w2")
      const waiting = yield* waitingOn(planner.id)
      const f2 = yield* Effect.forkChild(
        calls.call({
          call_id: id2,
          run: me.run.id,
          server: "huntaway",
          tool: "wait",
          args: { seconds: 20, reason: "CI" },
          answer: { request_id: "w2", rpc_id: 3 },
        }),
      )
      eq((yield* waiting).agent_wait?.call_id, id2)
      yield* calls.cancel(me.run.id, CallId.make(controlCallId(me.run.id, "w3")))
      eq((yield* reload(planner.id)).agent_wait?.call_id, id2)
      yield* calls.cancel(me.run.id, id2)
      yield* Fiber.join(f2)
      assert.isNull((yield* reload(planner.id)).agent_wait)
      eq((yield* me.input).filter((l) => at(l, "response", "request_id") === "w2").length, 0)
    }),
  )

  tAsked(
    "a restart starts the stored wait's command again",
    Effect.fnUntraced(function* ({ kiw, planner, me }, asked) {
      const repo = yield* repoOf(kiw)
      const args = { reason: "r", command: "until test -f go; do sleep 0.05; done; echo went", seconds: 600 }
      yield* startCutShort(me, planner.id, args, "c1", approvalOf(asked))
      yield* (yield* FileSystem.FileSystem).writeFileString(`${repo}/go`, "").pipe(Effect.orDie)
      const v = ok(yield* onServer(call(me, "wait", args, "c1"), approvalOf(asked)))
      deep([...pick(v, "ended", "command"), (yield* Ref.get(asked)).length], ["command_exited", { exit_code: 0, output: "went\n" }, 1])
    }),
    { live: true },
  )
})

describe("background_wait", () => {
  tKiwi(
    "records the shells the agent waits on, among those it has going",
    Effect.fnUntraced(function* ({ planner, me }) {
      const dirs = yield* RunDir
      eq(
        err(yield* call(me, "background_wait", { task_id: "b1" })),
        'You have no background task "b1" going. Pass the ID the Bash tool gave back when it started the command in the background; you have none going.',
      )
      const background = yield* BackgroundWork
      yield* background.setTasks(me.run.id, [
        { id: "b1", type: "local_bash", description: "Build", since: null, command: "make" },
        { id: "b2", type: "local_bash", description: null, since: null, command: "make" },
      ])
      yield* background.sync(me.run.id)
      assert.isNotNull((yield* reload(planner.id)).background_work)
      eq(
        err(yield* call(me, "background_wait", { task_id: "b9" })),
        'You have no background task "b9" going. Pass the ID the Bash tool gave back when it started the command in the background; yours are b1 (Build), b2 (make).',
      )
      deep(ok(yield* call(me, "background_wait", { task_id: " b1 " })), { ok: true, note: BACKGROUND_WAITING })
      deep(ok(yield* call(me, "background_wait", { task_id: "b2" })), { ok: true, note: BACKGROUND_WAITING })
      deep(yield* dirs.backgroundWaited(me.run.id), ["b1", "b2"])
      deep(ok(yield* call(me, "background_wait", { task_id: "b1", waiting: false })), { ok: true, note: BACKGROUND_NOT_WAITING })
      deep(yield* dirs.backgroundWaited(me.run.id), ["b2"])
      yield* call(me, "background_wait", { task_id: "b2", waiting: false })
      deep(yield* dirs.backgroundWaited(me.run.id), [])
    }),
  )
})
