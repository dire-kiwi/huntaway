import { assert, describe } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import { ChildProcessSpawner } from "effect/process"
import { tempDir, TestBoard } from "@huntaway/testing"
import { Status } from "@huntaway/contracts"
import type { Task } from "@huntaway/contracts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { StatusScripts } from "./StatusScripts.ts"
import * as H from "./tests/helpers.ts"
import { runScript } from "./worktree/scripts.ts"

const live = H.makeTest("live", (e) => e.pipe(Effect.scoped, Effect.provide(TestBoard())))
const move = (task: Task, status: Status) => H.setColumns(task.id, { status })
const settled = Effect.andThen(
  Effect.flatMap(Reactor, (r) => r.idle),
  Effect.flatMap(StatusScripts, (s) => s.idle),
)
const notices = (task: Task) => Effect.map(H.noticeItems(task.id), (xs) => xs.map(({ text, detail }) => ({ text, detail })))
const projectAndTask = Effect.gen(function* () {
  const project = yield* H.projectOn(yield* tempDir, { base_branch: null })
  return { dir: project.repo_path, project, task: yield* H.makeTask(project, "Do it") }
})

describe("StatusScripts", () => {
  live("runs the status script for each status change, in order", function* () {
    const { dir, project, task } = yield* projectAndTask
    const log = `${dir}/log`
    yield* H.updateProject(project.id, { status_script: `echo "$IA_TASK_KEY $IA_OLD_STATUS $IA_NEW_STATUS $PWD" >> ${log}\necho moved` })
    yield* move(task, "in_progress")
    yield* H.setColumns(task.id, { title: "Renamed" })
    for (const s of ["in_progress", "in_review", "done"] as const) yield* move(task, s)
    yield* settled
    const key = `X-${task.number}`
    assert.strictEqual(yield* H.read(log), `${key} todo in_progress ${dir}\n${key} in_progress in_review ${dir}\n${key} in_review done ${dir}\n`)
    let ev = yield* notices(task)
    assert.strictEqual(ev.length, 3)
    assert.deepStrictEqual(ev[0], { text: "Status script ran (To do → In progress)", detail: "moved" })
    yield* H.updateProject(project.id, { status_script: "echo nope >&2; exit 3" })
    yield* move(task, "todo")
    yield* settled
    ev = yield* notices(task)
    assert.strictEqual(ev.at(-1)?.text, "Status script failed (Done → To do)")
    assert.include(ev.at(-1)?.detail, "nope")
  })

  live("runs a column's script when a task moves into its column, after the status script", function* () {
    const { dir, project, task } = yield* projectAndTask
    const log = `${dir}/log`
    yield* H.updateProject(project.id, { status_scripts: { done: `echo "done $IA_OLD_STATUS" >> ${log}`, in_review: `echo review >> ${log}` } })
    for (const s of ["in_progress", "in_review", "in_progress", "done"] as const) yield* move(task, s)
    yield* settled
    assert.strictEqual(yield* H.read(log), "review\ndone in_progress\n")
    H.eq(
      (yield* notices(task)).map((e) => e.text),
      ["In review script ran (In progress → In review)", "Done script ran (In progress → Done)"],
    )
    yield* H.updateProject(project.id, { status_script: `echo any >> ${log}` })
    yield* move(task, "in_review")
    yield* move(task, "todo")
    yield* settled
    assert.strictEqual(yield* H.read(log), "review\ndone in_progress\nany\nreview\nany\n")
  })

  live("runs nothing without a script", function* () {
    const { task } = yield* projectAndTask
    yield* move(task, "in_progress")
    yield* settled
    assert.deepStrictEqual(yield* notices(task), [])
  })

  live("runs changes made at once in the order they were made", function* () {
    const { dir, project, task } = yield* projectAndTask
    const log = `${dir}/log`
    yield* H.updateProject(project.id, { status_script: `echo "$IA_OLD_STATUS $IA_NEW_STATUS" >> ${log}` })
    const statuses = Status.literals
    yield* Effect.forEach(
      [0, 1, 2, 3],
      (i) =>
        Effect.forEach(
          Array.from({ length: 25 }, (_, n) => statuses[(i * 3 + n) % statuses.length] ?? "todo"),
          (s) => Effect.andThen(move(task, s), Effect.yieldNow),
          { concurrency: 1 },
        ),
      { concurrency: 4 },
    )
    yield* settled
    const text = yield* H.read(log)
    let at = "todo"
    const lines = text.split("\n").filter((l) => l !== "")
    for (const line of lines) {
      const [old, next] = line.split(" ")
      assert.strictEqual(old, at, `out of order:\n${text}`)
      at = next ?? ""
    }
    assert.isTrue(lines.length > 10)
    assert.strictEqual(at, (yield* (yield* Tasks).get(task.id)).status)
  })

  live("stops a script that runs over, with what it started", function* () {
    const dir = yield* tempDir
    const [config, spawner] = [yield* ServerConfig, yield* ChildProcessSpawner.ChildProcessSpawner]
    const e = yield* Effect.flip(
      runScript({ spawner, agentEnv: config.agentEnv }, `sleep 600 & echo $! > ${dir}/pid; echo started; wait`, dir, [], "500 millis"),
    )
    assert.include(e.reason, "stopped it")
    assert.include(e.reason, "started")
    const pid = (yield* H.read(`${dir}/pid`)).trim()
    const stat = yield* Effect.flatMap(FileSystem.FileSystem, (fs) => fs.readFileString(`/proc/${pid}/stat`)).pipe(Effect.orElseSucceed(() => ""))
    assert.isTrue(stat === "" || stat.includes(") Z "), `sleep ${pid} is still running: ${stat}`)
  })
})
