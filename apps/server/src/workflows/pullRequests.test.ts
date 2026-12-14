import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, FileSystem } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { SqlClient } from "effect/sql"
import { TaskId } from "@huntaway/contracts"
import { fakeGitHub, git, tempDir } from "@huntaway/testing"
import type { FakeGitHub } from "@huntaway/testing"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { Threads } from "../threads/Threads.ts"
import { OpenPrTarget } from "./engine/core.ts"
import * as B from "./tests/board.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const TARGET = { remote: "origin", repo: "o/r" }

const remote = (fake: FakeGitHub, gh?: string) =>
  Effect.gen(function* () {
    const [dir, fs] = [yield* tempDir, yield* FileSystem.FileSystem]
    const [bare, ssh] = [`${dir}/remote.git`, `${dir}/fake-ssh`]
    yield* git(dir, ["init", "-q", "--bare", bare])
    yield* fs.writeFileString(ssh, `#!/bin/sh\nexec git receive-pack '${bare}'\n`).pipe(Effect.orDie)
    yield* fs.chmod(ssh, 0o755).pipe(Effect.orDie)
    const config: Partial<ServerConfigShape> = {
      ghBin: gh ?? fake.bin,
      agentEnv: { GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1", GIT_SSH_COMMAND: ssh, GIT_SSH_VARIANT: "ssh" },
    }
    return { bare, config }
  })

const withOrigin = (dir: string) => git(dir, ["remote", "add", "origin", "ssh://git@example.invalid/o/r.git"])
const says = (text: string) =>
  Effect.flatMap(Threads, (threads) => threads.appendFromAgent(B.TASK, [{ type: "item.added", item: { id: "said-1", type: "assistant_message", text } }])).pipe(
    Effect.orDie,
  )

describe("pull request steps", () => {
  it.effect("a pull request step pushes the branch and opens it", () =>
    Effect.gen(function* () {
      const fake = yield* fakeGitHub({ repos: { "o/r": { pulls: [] } } })
      const { bare, config } = yield* remote(fake)
      yield* B.onBoard(
        Effect.gen(function* () {
          const dir = yield* B.workable({ status: "in_progress" })
          yield* withOrigin(dir)
          yield* says("Fixed the thing.")
          const w = yield* B.make(
            B.g(
              [B.trig("t", "manual"), { id: "pr", kind: "open_pr", title: "{{task.key}}: {{task.title}}", draft: true }, B.setSt("m", "in_review")],
              "t:out->pr, pr:opened->m, pr:exists->m",
            ),
          )
          const run = (yield* B.engine).run(w.id, B.TASK).pipe(Effect.provideService(OpenPrTarget, TARGET))
          const url = "https://github.com/o/r/pull/1"
          const first = yield* run
          const [t, pull] = [yield* B.task(), yield* fake.pull("o/r", 1)]
          eq([first.nodes["pr"]?.state, first.nodes["pr"]?.port, first.nodes["pr"]?.text, t.pr_url, t.status], ["done", "opened", url, url, "in_review"])
          eq([pull?.title, pull?.body, pull?.base, pull?.head, pull?.isDraft], ["X-1: Fix the thing", "Fixed the thing.", "main", "ia/x-1", true])
          assert.match(yield* git(bare, ["rev-parse", "--verify", "refs/heads/ia/x-1"]), /^[0-9a-f]{40}$/)
          assert.strictEqual((yield* run).nodes["pr"]?.port, "exists")

          yield* B.setTask(B.TASK, { pr_url: null, branch: "main" })
          yield* git(dir, ["checkout", "-q", "main"])
          const none = (yield* run).nodes["pr"]
          assert.strictEqual(none?.port, "failed")
          assert.include(none?.text ?? "", "no commits of its own")

          yield* B.updateGraph(w.id, B.g([B.trig("t", "manual"), { id: "pr", kind: "open_pr" }, B.setSt("m", "needs_attention")], "t:out->pr, pr:failed->m"))
          yield* run
          const flagged = yield* B.task()
          assert.strictEqual(flagged.status, "needs_attention")
          assert.isTrue(
            (flagged.attention_reason ?? "").startsWith(`The workflow "Review" failed at Open a pull request: the task's branch has no commits`),
            flagged.attention_reason ?? "",
          )
        }),
        config,
      )
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.effect("a slow pull request step doesn't hold up other tasks' workflows", () =>
    Effect.gen(function* () {
      const [fake, dir, spawner, fs] = [
        yield* fakeGitHub({ repos: { "o/r": { pulls: [] } } }),
        yield* tempDir,
        yield* ChildProcessSpawner.ChildProcessSpawner,
        yield* FileSystem.FileSystem,
      ]
      const [started, go, gh] = [`${dir}/started`, `${dir}/go`, `${dir}/gh`]
      yield* spawner.string(ChildProcess.make("mkfifo", [started, go])).pipe(Effect.orDie)
      yield* fs
        .writeFileString(gh, `#!/bin/sh\ncase " $* " in *" create "*) echo started > '${started}'; read x < '${go}';; esac\nexec '${fake.bin}' "$@"\n`)
        .pipe(Effect.orDie)
      yield* fs.chmod(gh, 0o755).pipe(Effect.orDie)
      const { config } = yield* remote(fake, gh)
      yield* B.onBoard(
        Effect.gen(function* () {
          yield* withOrigin(yield* B.workable())
          const pr = yield* B.make(B.g([B.trig("t", "manual"), { id: "pr", kind: "open_pr" }], "t:out->pr"))
          const eng = yield* B.engine
          const slow = yield* Effect.forkChild(eng.run(pr.id, B.TASK).pipe(Effect.provideService(OpenPrTarget, TARGET)))
          const other = TaskId.make("t2")
          const sql = yield* SqlClient.SqlClient
          const row = {
            id: other,
            profile_id: "p",
            project_id: B.PROJECT,
            number: 2,
            title: "Other",
            status: "todo",
            last_activity_at: B.AT,
            created_at: B.AT,
            updated_at: B.AT,
          }
          yield* sql`INSERT INTO tasks ${sql.insert(row)}`.pipe(Effect.orDie)
          const move = yield* B.make(B.g([B.trig("t", "manual"), B.setSt("m", "in_review")], "t:out->m"), "Move")
          yield* fs.readFileString(started).pipe(Effect.orDie)
          yield* eng.run(move.id, other)
          assert.strictEqual((yield* B.task(other)).status, "in_review")
          yield* fs.writeFileString(go, "go\n").pipe(Effect.orDie)
          assert.strictEqual((yield* Fiber.join(slow)).nodes["pr"]?.port, "opened")
        }),
        config,
      )
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  it.effect("a task without a worktree goes to review with the pull request preset", () =>
    B.onBoard(
      Effect.gen(function* () {
        yield* B.workable({ status: "in_progress", task: { worktree_path: null, worktree_state: "none", branch: null } })
        const w = yield* B.make(
          B.g(
            [
              B.trig("start", "finished"),
              B.cond("commits", "has_commits"),
              { id: "pr", kind: "open_pr" },
              B.setSt("review", "in_review"),
              B.setSt("attention", "needs_attention"),
            ],
            "start:out->commits, commits:yes->pr, commits:no->review, pr:opened->review, pr:exists->review, pr:failed->attention",
          ),
        )
        yield* B.agentFinishes()
        const [t, run] = [yield* B.task(), (yield* B.runsOf(w)).find((r) => r.source === "finished")]
        eq([run?.nodes["commits"]?.port, run?.nodes["pr"]?.state, t.status, t.running], ["no", "skipped", "in_review", false])
      }),
    ),
  )
})
