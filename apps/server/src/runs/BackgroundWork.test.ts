import { assert, describe, it } from "@effect/vitest"
import { spawn } from "node:child_process"
import { Deferred, Effect, Exit, FileSystem } from "effect"
import { TestClock } from "effect/testing"
import type { TaskId } from "@huntaway/contracts"
import type { FakeAgent } from "@huntaway/testing"
import { Prompts } from "../agents/Prompts.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { detachable, labelOf, mayOutliveTurn, parseBackground } from "./background.ts"
import type { BackgroundTask } from "./background.ts"
import { BackgroundWork } from "./BackgroundWork.ts"
import { TASK_ENV } from "./devServers/proc.ts"
import { SUPPORTED } from "./DevServers.ts"
import { RunInput } from "./RunInput.ts"
import { Runs } from "./Runs.ts"
import { AT, boardTest, claudeReplay, claudeResult, claudeSaid as said, ended, output, runBoard as run, runningAgent } from "./tests/helpers.ts"

const running = runningAgent()
const result = claudeResult()
const shells = (...ids: ReadonlyArray<string>) => ({
  type: "system",
  subtype: "background_tasks_changed",
  tasks: ids.map((id) => ({ task_id: id, task_type: "local_bash", description: `server ${id}` })),
})
const bgBash = (command: string, description = "server b1") => [
  {
    type: "assistant",
    parent_tool_use_id: null,
    message: { content: [{ type: "tool_use", id: "tu1", name: "Bash", input: { command, run_in_background: true } }] },
  },
  { type: "system", subtype: "background_tasks_changed", tasks: [{ task_id: "b1", task_type: "local_bash", description }] },
  { type: "system", subtype: "task_started", task_id: "b1", tool_use_id: "tu1", task_type: "local_bash", description },
]
const work = (id: TaskId) => Effect.flatMap(TaskRepo, (repo) => repo.get(id)).pipe(Effect.map((t) => t?.background_work ?? null))
const stopTasks = (agent: FakeAgent) =>
  Effect.map(agent.input, (lines) =>
    lines.flatMap((l) => {
      const r: unknown = typeof l === "object" && l !== null && "request" in l ? l.request : null
      return typeof r === "object" && r !== null && "subtype" in r && r.subtype === "stop_task" && typeof l === "object" && l !== null && "request_id" in l
        ? [l]
        : []
    }),
  )
const reqId = (msg: unknown) => (typeof msg === "object" && msg !== null && "request_id" in msg ? msg.request_id : "")
const shell = (id: string, command: string, tool = "Bash"): BackgroundTask => ({ id, type: "local_bash", description: null, since: null, command, tool })
const kill = (pid: number) => {
  try {
    process.kill(pid, "SIGKILL")
  } catch {}
}

const SERVER_SCRIPT =
  "const s = require('node:net').createServer(); s.listen(0, '127.0.0.1', () => console.log('port ' + s.address().port + ' pid ' + process.pid))"
const AGENT_SCRIPT = `require('node:child_process').spawn(process.execPath, ['-e', "${SERVER_SCRIPT}"], { detached: true, stdio: ['ignore', 'inherit', 'ignore'] }); setInterval(() => {}, 1e9)`

describe("background work", () => {
  boardTest("a turn that leaves only a shell going leaves the task idle; a message goes straight in (HA-187)", function* () {
    const { task, agent } = yield* running
    yield* output(agent, bgBash("python3 -m http.server 0"))
    let w = yield* work(task)
    assert.deepStrictEqual(
      [w?.idle, w?.tasks.map((t) => [t.id, t.kind, t.description, t.command, t.waited])],
      [false, [["b1", "shell", "server b1", "python3 -m http.server 0", false]]],
    )
    yield* output(agent, [result])
    w = yield* work(task)
    assert.deepStrictEqual([w?.idle, w?.run_id, yield* agent.inputClosed], [true, agent.run.id, false])
    const t = yield* (yield* Runs).send(task, { text: "is it up?", source: "user" })
    assert.strictEqual(t.queued_message, null)
    yield* (yield* BackgroundWork).sync(agent.run.id)
    assert.strictEqual((yield* work(task))?.idle, false)
    yield* output(agent, [claudeReplay(t.steering[0]?.id ?? "", "is it up?"), result])
    assert.strictEqual((yield* work(task))?.idle, true)
    yield* output(agent, [shells()])
    assert.deepStrictEqual([yield* work(task), yield* agent.inputClosed], [null, false])
    yield* TestClock.adjust("120 seconds")
    yield* (yield* RunInput).settled(agent.run.id, "grace")
    assert.isTrue(yield* agent.inputClosed)
  })

  boardTest("a turn the agent takes on its own shows the task working from its first message; its later ones show nothing anew", function* () {
    const { task, agent } = yield* running
    yield* output(agent, [...bgBash("make watch"), result])
    assert.strictEqual((yield* work(task))?.idle, true)
    yield* output(agent, [said("The build finished.")])
    assert.deepStrictEqual([(yield* agent.row).between_turns, (yield* work(task))?.idle], [false, false])
    const background = yield* BackgroundWork
    yield* background.setTasks(agent.run.id, [
      ...(yield* background.tasks(agent.run.id)),
      { id: "b2", type: "local_bash", description: "server b2", since: AT },
    ])
    yield* output(agent, [said("Starting it again.")])
    assert.deepStrictEqual(
      (yield* work(task))?.tasks.map((t) => t.id),
      ["b1"],
    )
    yield* output(agent, [result])
    const w = yield* work(task)
    assert.deepStrictEqual([w?.idle, w?.tasks.map((t) => t.id)], [true, ["b1", "b2"]])
  })

  boardTest("a subagent in the background, or a shell the agent waits on, keeps the task working", function* () {
    const { task, agent } = yield* running
    yield* output(agent, [{ ...shells("b1"), tasks: [{ task_id: "a1", task_type: "local_agent", description: "Explore" }, ...shells("b1").tasks] }, result])
    const w = yield* work(task)
    assert.deepStrictEqual([w?.idle, w?.tasks.map((t) => t.kind)], [false, ["subagent", "shell"]])

    const other = yield* running
    yield* output(other.agent, [shells("b1", "b2")])
    yield* (yield* FileSystem.FileSystem).writeFileString(`${other.agent.dir}/background-waited`, '["b2"]').pipe(Effect.orDie)
    yield* output(other.agent, [result])
    assert.deepStrictEqual([(yield* work(other.task))?.idle, (yield* work(other.task))?.tasks.map((t) => t.waited)], [false, [false, true]])
    yield* output(other.agent, [shells("b1")])
    assert.strictEqual((yield* work(other.task))?.idle, true)
  })

  it("files from older builds keep their tasks, of no known type, which hold the task", () => {
    assert.deepStrictEqual([parseBackground('["b1",null]\n').map((t) => t.id), parseBackground("2").length, parseBackground("nonsense")], [["b1", null], 2, []])
    assert.strictEqual(labelOf({ id: "b", type: "local_bash", description: "y".repeat(300), since: null }).length, 160)
  })

  boardTest("the banner's Stop asks Claude Code to stop the shells; once none is left the run ends, not as a stop", function* () {
    const [{ task, agent }, runs] = [yield* running, yield* Runs]
    yield* output(agent, [shells("b1", "b2"), result])
    assert.deepStrictEqual(yield* runs.stopBackground(task, "b2"), ["b2"])
    const sent = yield* stopTasks(agent)
    assert.deepStrictEqual(
      sent.map((l) => (typeof l === "object" && l !== null && "request" in l ? l.request : null)),
      [{ subtype: "stop_task", task_id: "b2" }],
    )
    yield* output(agent, [shells("b1"), { type: "control_response", response: { subtype: "success", request_id: reqId(sent[0]), response: {} } }])
    assert.deepStrictEqual([yield* agent.inputClosed, (yield* agent.row).stop], [false, "none"])
    yield* runs.stopBackground(task, null)
    yield* output(agent, [shells()])
    assert.deepStrictEqual([yield* agent.inputClosed, (yield* agent.row).stop], [true, "none"])
    assert.strictEqual((yield* Effect.flip(runs.stopBackground(task, null))).reason, "the agent has no background shells going")
  })

  boardTest("a Claude Code that refuses to stop a shell, or doesn't within 10 s, gets the run's stop", function* () {
    const runs = yield* Runs
    const refused = yield* running
    yield* output(refused.agent, [shells("b1"), result])
    yield* runs.stopBackground(refused.task, null)
    const [asked] = yield* stopTasks(refused.agent)
    yield* output(refused.agent, [{ type: "control_response", response: { subtype: "error", request_id: reqId(asked), error: "stop_task is not supported" } }])
    assert.deepStrictEqual([(yield* refused.agent.row).stop, yield* refused.agent.inputClosed], ["requested", true])

    const silent = yield* running
    yield* output(silent.agent, [shells("b1"), result])
    yield* runs.stopBackground(silent.task, null)
    yield* TestClock.adjust("10 seconds")
    yield* (yield* RunInput).settled(silent.agent.run.id, "shells")
    assert.strictEqual((yield* silent.agent.row).stop, "requested")
  })

  boardTest("what a run's end stopped is noted once in the next prompt, after a command", function* () {
    const { task, agent } = yield* running
    yield* output(agent, [...bgBash("astro   dev\n--port 4331", "Start the dev server"), result])
    yield* (yield* Runs).stop(task)
    yield* ended(agent, { code: null, signal: 15 })
    assert.isNull(yield* work(task))
    const [background, prompts] = [yield* BackgroundWork, yield* Prompts]
    const lost = yield* background.takeLost(task)
    assert.deepStrictEqual(lost, [{ kind: "shell", label: "astro dev --port 4331 (Start the dev server)" }])
    const command = yield* prompts.start(task, "/code-review high", lost)
    assert.isTrue(command.startsWith("/code-review high\n\nNote: this background work of yours was stopped"), command)
    assert.include(command, "- shell: astro dev --port 4331 (Start the dev server)")
    assert.isTrue((yield* prompts.start(task, "is it up?", lost)).startsWith("Note: this background work"))
    assert.deepStrictEqual(yield* background.takeLost(task), [])
  })

  boardTest("a shell that ended during a turn whose outcome the agent wasn't given gets FOLLOW_UP_GRACE; one taken in doesn't", function* () {
    const { agent } = yield* running
    yield* output(agent, [shells("b1"), shells(), result])
    assert.isFalse(yield* agent.inputClosed)
    yield* TestClock.adjust("15 seconds")
    yield* (yield* RunInput).settled(agent.run.id, "grace")
    assert.isTrue(yield* agent.inputClosed)

    const told = yield* running
    yield* output(told.agent, [
      shells("b2"),
      shells(),
      { ...claudeReplay("n1", "<task-notification><task-id>b2</task-id></task-notification>"), origin: { kind: "task-notification" } },
      result,
    ])
    assert.isTrue(yield* told.agent.inputClosed)
  })

  it("only Bash shells that aren't tests, builds or waits, and that the agent doesn't wait on, can be left running (HA-409)", () => {
    const allowed: ReadonlyArray<string | null> = [
      "astro dev --port 4331",
      "cd /home/me/worktrees/22-dex/frontend && npx astro dev --port 4331 > $TMPDIR/astro.log 2>&1",
      "npx vite",
      "pnpm preview",
      "rm -rf .preview && pnpm preview",
      "npm run dev -- --port 5199 --strictPort",
      "pnpm dev > /tmp/dev.log 2>&1",
      "pnpm dev:web",
      "PORT=4000 npm start",
      "pnpm run start",
      "python3 -m http.server 0 --bind 127.0.0.1",
      "bundle exec rails server",
      "pnpm run storybook",
      "exec npx expo start --web --port 8091 > .expo/web.log 2>&1",
      "export GNUPGHOME=/tmp/g KIWIPASS_TOKEN=t\nexec target/release/kiwipass-server --bind 127.0.0.1:7979 --web-dir web/dist > target/tmp/server.log 2>&1",
      "CI=1 exec npx expo start --web --port 8091 > $TMPDIR/expo.log 2>&1",
      "nohup ./bin/api-server --port 0",
      "npx http-server -p 8080",
      "./node_modules/.bin/react-native start",
      "next start -p 3001",
      "node apps/server/dist/main.js",
      "tail -f /var/log/dev.log",
      "tail -f logs/api-server",
      "astro dev --config test.config.mjs",
      "scripts/test-server.sh --seed",
      "npx serve ./build",
      "npx http-server ./test-fixtures",
      "python3 -m http.server 8000 -d ./build",
      "python3 -m http.server --directory ./build 8000",
      "pnpm -C /home/me/worktrees/120-fix-flaky-tests dev",
      "pnpm -C packages/test-app dev",
      "vite --config ./vite.test.config.ts",
      "vite --root /x/worktrees/12-fix-build",
      "astro dev --config ./test.config.mjs",
      "pnpm --filter web-test dev",
      "pnpm --filter test-app dev",
      "pnpm --filter ci-dashboard dev",
      "pnpm --filter ./apps/web-e2e dev",
      "pnpm dev 2>&1 | tee $TMPDIR/dev-build.log",
      null,
    ]
    for (const c of allowed) assert.isTrue(mayOutliveTurn(c), String(c))
    const blocked = [
      "timeout 1200 pnpm test > $TMPDIR/test.log 2>&1",
      "cd apps/server && timeout 900 pnpm test > $TMPDIR/test.log 2>&1",
      "cd apps/server && pnpm test > $TMPDIR/test.log 2>&1",
      "pnpm test:ui 2>/dev/null | tail -40",
      "cd server && cargo test > /tmp/x.log 2>&1",
      "cargo test --features dev-tools",
      "pnpm --filter server build",
      "make test-rust; make test-go",
      "vite build",
      "pytest -x tests/",
      'until grep -q "test exit" $TMPDIR/test.log 2>/dev/null; do sleep 5; done',
      "for i in 1 2 3; do pnpm exec vp test --project browser 2>/dev/null; done",
      "cd /home/me/worktrees/405-background-work-and-dev-servers && pnpm install",
      "node scripts/build.mjs",
      "node scripts/ui-check.mjs --env $TMPDIR/server-env",
      "./run-tests.sh",
      "tsx src/foo.test.ts",
      ". $TMPDIR/ia330-env; scripts/ia-api start TES-1 >/dev/null; scripts/ia-api wait-idle TES-1 --timeout 400 --approve",
      "cd /var/tmp/mobile/server-ts && (npm ci > $TMPDIR/ci-server.log 2>&1; echo server $?)",
      "cargo build --release -p kiwipass-server",
      "nohup timeout 900 pnpm test",
      "cd mobile/android && ./gradlew assembleDebug --no-daemon -q > build-log.txt 2>&1",
    ]
    for (const c of blocked) assert.isFalse(mayOutliveTurn(c), c)
    const dev = shell("b1", "pnpm dev")
    const described = (command: string, description: string): BackgroundTask => ({ ...shell("b1", command), description })
    const emailDev = "node --input-type=module < $TMPDIR/email-dev.mjs > $TMPDIR/email-dev.log 2>&1"
    const detachCases: ReadonlyArray<readonly [ReadonlyArray<BackgroundTask>, ReadonlyArray<string>, boolean]> = [
      [[dev], [], true],
      [[], [], false],
      [[dev], ["b1"], false],
      [[dev, shell("b2", "pnpm test")], [], false],
      [[dev, shell("m1", "tail -f server.log", "Monitor")], [], false],
      [[dev, { id: "a1", type: "local_agent", description: "Explore", since: null }], [], false],
      [[{ id: "b1", type: null, description: "pnpm dev", since: null, command: "pnpm dev", tool: "Bash" }], [], false],
      [[described(emailDev, "Restart the email template preview server")], [], true],
      [[described("node scripts/probe.mjs", "Check the subscription emails arrive")], [], false],
    ]
    for (const [tasks, waited, expected] of detachCases) assert.strictEqual(detachable(tasks, waited), expected)
    for (const [cmd, desc, expected] of [
      [emailDev, "Run the email script", true],
      [emailDev, "Run the e2e tests", false],
      [emailDev, "Wait for the deploy to finish", false],
      ["pnpm test", "Start the dev server", false],
      ["pnpm dev", "Run the tests", true],
    ] as const) {
      assert.strictEqual(mayOutliveTurn(cmd, desc), expected)
    }
  })

  it.effect.skipIf(!SUPPORTED)(
    "a turn that ends with only a dev server listening ends its run, leaving the server running; the task moves on (HA-409)",
    () =>
      run(
        Effect.gen(function* () {
          const [{ task, agent }, fs] = [yield* running, yield* FileSystem.FileSystem]
          const [up, agentGone] = [yield* Deferred.make<{ readonly port: number; readonly pid: number }, string>(), yield* Deferred.make<void>()]
          const proc = yield* Effect.acquireRelease(
            Effect.sync(() => {
              const p = spawn(process.execPath, ["-e", AGENT_SCRIPT], {
                detached: true,
                stdio: ["ignore", "pipe", "ignore"],
                env: { ...process.env, [TASK_ENV]: task },
              })
              let out = ""
              p.stdout.on("data", (d: Buffer) => {
                out += d.toString()
                const m = /port (\d+) pid (\d+)/.exec(out)
                if (m !== null) Deferred.doneUnsafe(up, Exit.succeed({ port: Number(m[1]), pid: Number(m[2]) }))
              })
              p.on("exit", () => Deferred.doneUnsafe(agentGone, Exit.void))
              return p
            }),
            (p) =>
              Effect.gen(function* () {
                if (p.pid !== undefined) kill(-p.pid)
                const s = yield* Deferred.await(up).pipe(Effect.option)
                if (s._tag === "Some") kill(s.value.pid)
              }),
          )
          yield* fs.writeFileString(`${agent.dir}/pid`, String(proc.pid ?? 0)).pipe(Effect.orDie)
          const listening = yield* Deferred.await(up)
          yield* output(agent, [...bgBash("pnpm dev"), result])
          assert.isFalse(yield* agent.inputClosed)
          yield* TestClock.adjust("1500 millis")
          yield* (yield* RunInput).settled(agent.run.id, "detach")
          yield* Deferred.await(agentGone)
          assert.doesNotThrow(() => process.kill(listening.pid, 0))
          const background = yield* BackgroundWork
          assert.deepStrictEqual(
            (yield* background.detached(agent.run.id)).map((t) => t.id),
            ["b1"],
          )
          yield* agent.end({ code: null, signal: 9 })
          yield* ended(agent, { code: null, signal: 9 })
          const after = yield* (yield* TaskRepo).get(task)
          assert.deepStrictEqual([after?.status, after?.attention_reason, after?.background_work], ["in_review", null, null])
          const lost = yield* background.takeLost(task)
          assert.deepStrictEqual(lost, [{ kind: "shell", label: "pnpm dev (server b1)", running: true }])
          const prompt = yield* (yield* Prompts).start(task, "is it up?", lost)
          assert.isTrue(prompt.startsWith("Note: this background work of yours was left running when your last run ended"), prompt)
          assert.notInclude(prompt, "was stopped")
        }),
      ),
    20_000,
  )

  boardTest("a test run left going, or a stopped turn, keeps the run as before", function* () {
    const { agent } = yield* running
    yield* output(agent, [...bgBash("pnpm test > $TMPDIR/t.log 2>&1"), result])
    yield* (yield* RunInput).settled(agent.run.id, "detach")
    assert.deepStrictEqual([yield* agent.inputClosed, yield* (yield* BackgroundWork).detached(agent.run.id)], [false, []])
  })
})
