import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, Fiber, Stream } from "effect"
import type { Scope } from "effect"
import { SqlClient } from "effect/sql"
import { TestBoard } from "@huntaway/testing"
import { ProfileId, ProjectId, RunId, TaskId } from "@huntaway/contracts"
import type { BoardEvent, NewTask, Task } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { TaskRefs } from "./TaskRefs.ts"
import { TaskRepo } from "./TaskRepo.ts"
import { Tasks } from "./Tasks.ts"
import { AT, deq, eq, isFalse, isTrue, tag } from "./tests/helpers.ts"

const seed = (name: string, key: string, more: { readonly archived?: boolean; readonly formerKeys?: ReadonlyArray<string> } = {}) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const [profile, project] = [ProfileId.make(name), ProjectId.make(`${name}-${key}`)]
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (${profile}, ${name}, ${AT})`
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, former_keys, archived_at, group_name) VALUES (${project}, ${profile}, ${`Project ${key}`}, ${key}, '/tmp/x', '/tmp/x/s', '/tmp/x/w', ${AT}, ${`[${(more.formerKeys ?? []).map((k) => `"${k}"`).join(",")}]`}, ${more.archived === true ? AT : null}, 'Shop')`
    return { profile, project }
  }).pipe(Effect.orDie)

const create = (input: NewTask) => Effect.flatMap(Tasks, (tasks) => tasks.create(input, Actor.user))
const del = (id: TaskId) => Effect.flatMap(Tasks, (tasks) => tasks.delete(id, { deleteBranch: false }, Actor.user))
const insertRaw = (fields: Record<string, string | number | null>) =>
  Effect.flatMap(
    SqlClient.SqlClient,
    (sql) => sql`INSERT INTO tasks ${sql.insert({ profile_id: "me", last_activity_at: AT, created_at: AT, updated_at: AT, ...fields })}`,
  ).pipe(Effect.orDie)
type Env = Tasks | TaskRepo | TaskRefs | Events | Db | SqlClient.SqlClient | Scope.Scope
const test =
  (name: string) =>
  <E>(body: Effect.Effect<void, E, Env>) =>
    it.effect(name, () => body.pipe(Effect.scoped, Effect.provide(TestBoard())))
const describeEvent = (e: BoardEvent) => (e.type === "task" ? `task ${e.task.title}` : e.type === "task_deleted" ? `deleted ${e.id}` : e.type)
const ids = (list: ReadonlyArray<Task>) => list.map((t) => t.id).toSorted()
const sorted = (list: ReadonlyArray<string>) => list.toSorted()
const line = (t: Pick<Task, "id" | "worktree_state" | "worktree_path">) => `${t.id} ${t.worktree_state} ${t.worktree_path}`
const stateOf = (t: Task) => ({ id: t.id, kind: t.kind, status: t.status, running: t.running, review: t.review, attention_reason: t.attention_reason })

describe("Tasks", () => {
  test("numbers project and projectless tasks, enforces refusals, and protects assistant")(
    Effect.gen(function* () {
      const [tasks, repo, db] = [yield* Tasks, yield* TaskRepo, yield* Db]
      const { profile, project } = yield* seed("me", "WEB")
      const row = (profile_id: ProfileId) => ({
        family: "project" as const,
        profile_id,
        project_id: project,
        columns: { title: "x", status: "todo" as const },
        generateTitle: false,
      })
      isTrue(Exit.isFailure(yield* db.tx(repo.insert(TaskId.make("a"), row(ProfileId.make("nobody")), AT)).pipe(Effect.exit)))
      const one = yield* create({ project_id: project, title: "One" })
      const two = yield* create({ project_id: project, title: "Two" })
      deq([one.number, one.key, two.number, two.key, two.position], [1, "WEB-1", 2, "WEB-2", 2])
      yield* del(two.id)
      eq((yield* create({ project_id: project, title: "Three" })).key, "WEB-3")
      const [s1, s2, g1] = [
        yield* create({ profile_id: profile }),
        yield* create({ profile_id: profile, title: "Notes" }),
        yield* create({ profile_id: profile, group: "Shop", title: "Plan" }),
      ]
      deq([s1.key, s1.title, s1.task_type, s2.key, g1.key, g1.group_name], ["S-1", "New scratch task", "scratch", "S-2", "G-1", "Shop"])
      yield* del(s2.id)
      eq((yield* create({ profile_id: profile })).key, "S-2")
      const old = yield* seed("me", "OLD", { archived: true })
      eq(yield* tag(create({ project_id: ProjectId.make("nope"), title: "x" })), "ProjectNotFound")
      const archived = yield* create({ project_id: old.project, title: "x" }).pipe(Effect.flip)
      deq([archived._tag, archived._tag === "Conflict" ? archived.reason : null], ["Conflict", "archived"])
      eq(yield* tag(create({ profile_id: ProfileId.make("nobody") })), "ProfileNotFound")
      eq(yield* tag(tasks.list({ _tag: "ByProject", project_id: ProjectId.make("nope") })), "ProjectNotFound")
      yield* insertRaw({ id: "assistant", task_type: "assistant", number: 1, title: "Assistant" })
      const refused = yield* del(TaskId.make("assistant")).pipe(Effect.flip)
      deq([refused._tag, refused._tag === "Conflict" ? refused.reason : null], ["Conflict", "in_use"])
    }),
  )

  test("emits events after commit and serialises concurrent updates")(
    Effect.gen(function* () {
      const [tasks, events] = [yield* Tasks, yield* Events]
      const { project } = yield* seed("me", "WEB")
      const t = yield* create({ project_id: project, title: "Fix it" })
      const watch = yield* events.watch(undefined)
      const seen = yield* watch.live.pipe(Stream.take(1), Stream.runCollect, Effect.forkChild)
      eq(yield* tag(tasks.update(t.id, { title: " " }, Actor.user)), "Invalid")
      eq(yield* events.seq, watch.seq, "nothing published for a refused update")
      const updated = yield* tasks.update(t.id, { title: "Fixed" }, Actor.user)
      deq([updated.title, updated.title_pinned], ["Fixed", true])
      const [event] = yield* Fiber.join(seen)
      deq(event?.type === "task" ? [event.task.id, event.task.title] : event, [t.id, "Fixed"])
      eq(yield* events.seq, watch.seq + 1)
      eq((yield* tasks.update(t.id, {}, Actor.user)).updated_at, updated.updated_at)
      eq(yield* events.seq, watch.seq + 1)
      const c = yield* create({ project_id: project, title: "Count" })
      const bump = tasks.change(c.id, (now) => ({ position: now.position + 1 }), Actor.board)
      yield* Fiber.joinAll(yield* Effect.forEach([bump, bump, bump], (e) => Effect.forkChild(e), { concurrency: 1 }))
      eq((yield* tasks.get(c.id)).position, c.position + 3)
      const a = yield* Effect.forkChild(tasks.update(c.id, { title: "A", description: "from A" }, Actor.user))
      const b = yield* Effect.forkChild(tasks.update(c.id, { title: "B", model: "haiku" }, Actor.user))
      yield* Fiber.joinAll([a, b])
      const both = yield* tasks.get(c.id)
      assert.include(["A", "B"], both.title)
      deq([both.description, both.model], ["from A", "haiku"])
    }),
  )

  test("deletes a task, cascades/fixes dependents, and reads queue/steers/malformed JSON")(
    Effect.gen(function* () {
      const [tasks, events, sql] = [yield* Tasks, yield* Events, yield* SqlClient.SqlClient]
      const { project } = yield* seed("me", "WEB")
      const target = yield* create({ project_id: project, title: "Target", use_worktree: true })
      const into = yield* create({ project_id: project, title: "Into", use_worktree: true, merges_into: target.key })
      const dependant = yield* create({ project_id: project, title: "After", depends_on: [target.id] })
      yield* tasks.update(into.id, { status: "in_review" }, Actor.board)
      yield* insertRaw({ id: "review", project_id: project, kind: "review", parent_id: target.id, title: "Review" })
      yield* sql`INSERT INTO task_queue (task_id, text, source, created_at) VALUES (${target.id}, 'next', 'user', ${AT})`.pipe(Effect.orDie)
      const watch = yield* events.watch(undefined)
      const seen = yield* watch.live.pipe(Stream.take(4), Stream.runCollect, Effect.forkChild)
      yield* del(target.id)
      eq(yield* tag(tasks.get(target.id)), "TaskNotFound")
      deq((yield* tasks.get(dependant.id)).depends_on, [])
      const held = yield* tasks.get(into.id)
      deq(
        [held.merges_into, held.status, held.attention_reason],
        [target.id, "needs_attention", "WEB-1, which this task merges into, was deleted: choose where it merges now"],
      )
      const left = yield* sql<{
        readonly n: number
      }>`SELECT (SELECT COUNT(*) FROM task_queue) + (SELECT COUNT(*) FROM tasks WHERE id IN ('review', ${target.id})) AS n`.pipe(Effect.orDie)
      eq(left[0]?.n, 0)
      const evs = (yield* Fiber.join(seen)).map(describeEvent)
      deq(evs.toSorted(), ["deleted review", `deleted ${target.id}`, "task After", "task Into"].toSorted())
      deq(
        evs.filter((d) => d.startsWith("deleted")),
        ["deleted review", `deleted ${target.id}`],
      )
      const busy = yield* create({ project_id: project, title: "Busy" })
      yield* sql`INSERT INTO task_queue (task_id, text, source, created_at) VALUES (${busy.id}, 'first', 'user', ${AT}), (${busy.id}, '', 'automation', ${AT}), (${busy.id}, 'second', 'agent', ${AT})`.pipe(
        Effect.orDie,
      )
      yield* sql`INSERT INTO task_steers (id, seq, task_id, run_id, text, source, automation_run_id, written, created_at) VALUES ('s1', 1, ${busy.id}, 'r', 'look', 'agent', NULL, 1, ${AT}), ('s2', 2, ${busy.id}, 'r', 'daily', 'routine', 'ar', 0, ${AT})`.pipe(
        Effect.orDie,
      )
      yield* sql`UPDATE tasks SET todos = 'not json', review = '{"thread_id": 3}' WHERE id = ${busy.id}`.pipe(Effect.orDie)
      const read = yield* tasks.get(busy.id)
      eq(read.queued_message, "first\n\nsecond")
      deq(read.steering, [
        { id: "s1", text: "look", from_agent: true, run_id: RunId.make("r"), written: true },
        { id: "s2", text: "daily", from_agent: true, run_id: RunId.make("r"), written: false, routine_runs: ["ar"], routine: true },
      ])
      deq([read.todos, read.review], [[], null])
    }),
  )

  test("lists a board's tasks without the threads that aren't on it")(
    Effect.gen(function* () {
      const tasks = yield* Tasks
      const { profile, project } = yield* seed("me", "WEB")
      const [code, scratch] = [yield* create({ project_id: project, title: "Code" }), yield* create({ profile_id: profile, title: "Scratch" })]
      for (const [tid, type, kind, parent] of [
        ["assistant", "assistant", "task", null],
        ["routine", "routine", "task", "assistant"],
        ["pens", "pens", "task", null],
        ["pen", "pen", "task", null],
        ["review", null, "review", code.id],
      ] as const)
        yield* insertRaw({ id: tid, project_id: kind === "review" ? project : null, kind, parent_id: parent, task_type: type, title: tid })
      for (const [q, want] of [
        [{ _tag: "ByProject", project_id: project }, [code.id]],
        [{ _tag: "ByProject", project_id: project, kind: "review" }, ["review"]],
        [{ _tag: "ByProfile", profile_id: profile }, [code.id, scratch.id]],
        [{ _tag: "ByProfile", profile_id: profile, include_assistant: true }, ["assistant", code.id, scratch.id]],
        [{ _tag: "Projectless", profile_id: profile }, [scratch.id]],
        [
          { _tag: "Projectless", profile_id: profile, include_assistant: true, include_pens: true, include_pen_threads: true },
          ["assistant", "pen", "pens", scratch.id],
        ],
      ] as const)
        deq(ids(yield* tasks.list(q)), sorted(want))
      const archived = yield* seed("me", "OLD", { archived: true })
      yield* insertRaw({ id: "shelved", project_id: archived.project, title: "Shelved" })
      deq(ids(yield* (yield* TaskRepo).all), sorted(["assistant", code.id, "pen", "pens", "review", scratch.id, "shelved"]))
    }),
  )
})

describe("TaskRepo startup reads and TaskRefs", () => {
  test("startup reads match reconciler filters over `all`")(
    Effect.gen(function* () {
      const [sql, repo] = [yield* SqlClient.SqlClient, yield* TaskRepo]
      const [web, api] = [yield* seed("me", "WEB"), yield* seed("me", "API")]
      const mk = (project: ProjectId, title: string) => Effect.map(create({ project_id: project, title }), (t) => t.id)
      const [open, done, linked, plain, other, settingUp] = [
        yield* mk(web.project, "Open"),
        yield* mk(web.project, "Done"),
        yield* mk(web.project, "Linked"),
        yield* mk(web.project, "Plain"),
        yield* mk(api.project, "Other"),
        yield* mk(api.project, "Setting up"),
      ]
      const routine = yield* create({ profile_id: web.profile, title: "A routine's run" })
      for (const [id, columns] of [
        [open, "pr_url = 'https://github.com/o/r/pull/1', restack = 'due', worktree_state = 'tearing_down', worktree_path = '/tmp/wt'"],
        [done, "pr_url = 'https://github.com/o/r/pull/2', restack = 'due', status = 'done', worktree_state = 'setting_up'"],
        [linked, "pr_url = 'https://github.com/o/r/pull/3', github_stack = 7, restack = 'conflict'"],
        [plain, "context_detail = 'not a task column', review = 'not json'"],
        [other, "pr_url = 'https://github.com/o/r/pull/4', running = 1, status = 'needs_attention', attention_reason = 'Asked'"],
        [settingUp, "worktree_state = 'setting_up'"],
        [routine.id, "task_type = 'routine', restack = 'due', worktree_state = 'setting_up'"],
      ] as const)
        yield* sql.unsafe(`UPDATE tasks SET ${columns} WHERE id = ?`, [id]).pipe(Effect.orDie)
      const all = yield* repo.all
      const flux = all.filter((t) => t.worktree_state === "setting_up" || t.worktree_state === "tearing_down")
      const due = all.filter((t) => t.kind === "task" && t.restack === "due" && t.status !== "done")
      const unstacked = all.flatMap((t) =>
        t.kind === "task" && t.status !== "done" && t.github_stack === null && t.pr_url !== null && t.project_id !== null ? [t.project_id] : [],
      )
      const gotFlux = yield* repo.worktreesInFlux
      deq(yield* repo.unstackedPrProjects, [...new Set(unstacked)])
      deq(gotFlux.map(line), flux.map(line))
      deq(
        yield* repo.restacksDue,
        due.map((t) => t.id),
      )
      deq(yield* repo.states, all.map(stateOf))
      deq(yield* repo.unstackedPrProjects, [api.project, web.project])
      deq(
        gotFlux.map((t) => t.id),
        [settingUp, open, done],
      )
      deq(yield* repo.restacksDue, [open])
      isFalse((yield* repo.states).some((t) => t.id === routine.id))
    }),
  )

  test("TaskRefs finds a task by id, key in any case, former key, or <profile>:<key>")(
    Effect.gen(function* () {
      const refs = yield* TaskRefs
      const [mine, theirs, other] = [yield* seed("me", "WEB", { formerKeys: ["SHOP"] }), yield* seed("work", "SD"), yield* seed("other", "WEB")]
      const [t, sd, s] = [
        yield* create({ project_id: mine.project, title: "Mine" }),
        yield* create({ project_id: theirs.project, title: "Theirs" }),
        yield* create({ profile_id: mine.profile, title: "Notes" }),
      ]
      const idOf = (ref: string, within?: Parameters<typeof refs.resolve>[1]) => Effect.map(refs.resolve(ref, within), (x) => x.id)
      for (const [ref, want] of [
        [t.id, t.id],
        ["sd-1", sd.id],
        ["work:SD-1", sd.id],
        ["me:shop-1", t.id],
        ["me:S-1", s.id],
      ] as const)
        eq(yield* idOf(ref), want, ref)
      yield* create({ project_id: other.project, title: "Other" })
      eq(yield* tag(refs.resolve("WEB-1")), "TaskRefAmbiguous")
      eq(yield* idOf("WEB-1", { own: mine.profile }), t.id)
      eq(yield* idOf("me:WEB-1"), t.id)
      for (const missing of ["WEB-9", "nope", "work:WEB-1", "X-"]) eq(yield* tag(refs.resolve(missing)), "TaskNotFound", missing)
    }),
  )
})
