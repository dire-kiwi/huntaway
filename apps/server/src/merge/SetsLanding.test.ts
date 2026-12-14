import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import type { Project, Task } from "@huntaway/contracts"
import { git, gitRepo } from "@huntaway/testing"
import { Worktrees } from "../git/Worktrees.ts"
import { change, reload } from "../mcp/tools/tests/wait.ts"
import { Actor } from "../platform/Changes.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { Runs } from "../runs/Runs.ts"
import type { TaskColumns } from "../tasks/decide.ts"
import { Tasks } from "../tasks/Tasks.ts"
import * as M from "./tests/rows.ts"

Object.assign(process.env, { GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" })
const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const test = <A, E>(name: string, body: Effect.Effect<A, E, M.BoardR>) => it.effect(name, () => M.board(body))

const projects = Effect.gen(function* () {
  const profile = (yield* (yield* Profiles).create({ name: "me" }).pipe(Effect.orDie)).id
  const one = (key: string) =>
    Effect.flatMap(gitRepo, (repo) =>
      Effect.flatMap(Projects, (p) => p.create({ profile_id: profile, name: key.toLowerCase(), key, repo_path: repo, base_branch: "main" })).pipe(Effect.orDie),
    )
  return { api: yield* one("API"), web: yield* one("WEB"), doc: yield* one("DOC") }
})

const createSet = (lead: Project, title: string, also: ReadonlyArray<Project>) =>
  Effect.gen(function* () {
    const tasks = yield* Tasks
    const made = yield* tasks.create({ project_id: lead.id, title, also_in: also.map((p) => p.key) }, Actor.user).pipe(Effect.orDie)
    const all: Array<Task> = [made]
    for (const p of also) {
      const found = (yield* tasks.list({ _tag: "ByProject", project_id: p.id }).pipe(Effect.orDie)).find((t) => t.lead_id === made.id && t.title === title)
      all.push(found ?? assert.fail(`no task of the set in ${p.key}`))
    }
    return all
  })

const nth = (all: ReadonlyArray<Task>, i: number): Task => all[i] ?? assert.fail(`the set has no task ${i}`)

const withWork = (t: Task) =>
  Effect.gen(function* () {
    const ready = yield* (yield* Worktrees).setup(t.id).pipe(Effect.orDie)
    yield* git(ready.worktree_path ?? "", ["commit", "-q", "--allow-empty", "-m", t.title])
    yield* change(t.id, { status: "in_review" })
    return yield* reload(t.id)
  })

const boardChange = (t: Task, columns: TaskColumns) =>
  Effect.andThen(Effect.flatMap(Tasks, (tasks) => tasks.change(t.id, () => columns, Actor.board)).pipe(Effect.orDie), M.settle())
const leads = (tasks: ReadonlyArray<Task>) => Effect.forEach(tasks, (t) => Effect.map(reload(t.id), (x) => x.lead_id ?? null), { concurrency: 1 })
const del = (t: Task) => Effect.flatMap(Tasks, (tasks) => tasks.delete(t.id, { deleteBranch: false }, Actor.user)).pipe(Effect.orDie)

describe("a set lands together", () => {
  test(
    "Ready for merge waits for every open task of the set, then each merges in its own project's queue",
    Effect.gen(function* () {
      const { api, web, doc } = yield* projects
      const made = yield* createSet(api, "API and client", [web, doc])
      const [a, w, closed] = [yield* withWork(nth(made, 0)), yield* withWork(nth(made, 1)), nth(made, 2)]
      eq([a.branch, w.branch], ["ia/api-1-api-and-client", "ia/api-1-api-and-client"])
      yield* M.moveTask(closed.id, "done", "not_done")
      yield* M.moveTask(a.id, "ready_for_merge")
      const aNow = yield* reload(a.id)
      eq([aNow.status, aNow.merging, yield* M.lastPrompt(a.id)], ["ready_for_merge", true, ""])
      assert.include(
        yield* M.notices(a.id),
        "Waits for the rest of its set before it merges: WEB-1 (In review). Once every open task of the set is in Ready for merge, each merges in its own project's queue",
      )
      yield* M.moveTask(w.id, "ready_for_merge")
      assert.include(yield* M.lastPrompt(a.id), `Merge branch \`${a.branch}\` into \`main\``)
      assert.include(yield* M.lastPrompt(w.id), `Merge branch \`${w.branch}\` into \`main\``)
      assert.notInclude((yield* M.notices(w.id)).join("\n"), "Waits for the rest of its set")
    }),
  )

  test(
    "a merge failing once others of the set merged is told to the lead's thread",
    Effect.gen(function* () {
      const { api, web, doc } = yield* projects
      const made = yield* createSet(api, "Three ways", [web, doc])
      const tasks = [yield* withWork(nth(made, 0)), yield* withWork(nth(made, 1)), yield* withWork(nth(made, 2))]
      for (const t of tasks) yield* M.moveTask(t.id, "ready_for_merge")
      const [a, w, d] = [nth(tasks, 0), nth(tasks, 1), nth(tasks, 2)]
      yield* M.moveTask(a.id, "done")
      yield* M.moveTask(d.id, "done")
      yield* boardChange(w, { status: "ready_for_merge", attention_reason: null, running: true })
      yield* boardChange(w, { merging: false, running: false })
      assert.notInclude((yield* M.notices(a.id)).join("\n"), "couldn't merge")
      yield* boardChange(w, { merging: true, running: true })
      yield* boardChange(w, { status: "needs_attention", attention_reason: "Merge conflict in client.ts", running: false })
      assert.include(
        yield* M.notices(a.id),
        "WEB-1 couldn't merge, after API-1, DOC-1 of its set have merged: Merge conflict in client.ts. The set's tasks not merged yet wait until it's in Ready for merge again; settle it with WEB-1, or close it as not done",
      )
      assert.notInclude((yield* M.notices(w.id)).join("\n"), "couldn't merge, after")
    }),
  )

  test(
    "a message to a set's task waiting for the rest takes it out of Ready for merge while its agent works",
    Effect.gen(function* () {
      const { api, web } = yield* projects
      const made = yield* createSet(api, "Talk", [web])
      const a = yield* withWork(nth(made, 0))
      yield* withWork(nth(made, 1))
      yield* M.moveTask(a.id, "ready_for_merge")
      eq([(yield* reload(a.id)).status, yield* M.lastPrompt(a.id)], ["ready_for_merge", ""])
      yield* Effect.flatMap(Runs, (runs) => runs.send(a.id, { text: "One more thing", source: "user" })).pipe(Effect.ignore)
      yield* M.settle()
      const now = yield* reload(a.id)
      eq([now.merging, now.remerge], [false, true])
      assert.include(yield* M.notices(a.id), "Out of Ready for merge while its agent works: it goes back to waiting for the rest of its set when it's done")
    }),
  )
})

describe("leaving the set", () => {
  test(
    "closing or deleting the lead hands the set on; one left is an ordinary task",
    Effect.gen(function* () {
      const { api, web, doc } = yield* projects
      const made = yield* createSet(api, "Handed on", [web, doc])
      const [a, w, d] = [nth(made, 0), nth(made, 1), nth(made, 2)]
      yield* M.moveTask(a.id, "done", "wont_fix")
      eq(yield* leads([a, w, d]), [w.id, null, w.id])
      yield* del(w)
      yield* M.settle()
      eq(yield* leads([a, d]), [d.id, null])
      yield* del(a)
      eq([yield* leads([d]), (yield* reload(d.id)).status], [[null], "todo"])

      const two = yield* createSet(api, "Two", [web])
      const [a2, w2] = [nth(two, 0), nth(two, 1)]
      assert.strictEqual(w2.lead_id, a2.id)
      yield* del(a2)
      eq(yield* leads([w2]), [null])
    }),
  )
})
