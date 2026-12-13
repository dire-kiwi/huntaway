import { assert, describe } from "@effect/vitest"
import { Effect, FileSystem, Option, Schema } from "effect"
import { fakeAgent, git, gitRepo } from "@huntaway/testing"
import type { Project, Task, TaskId } from "@huntaway/contracts"
import { Checkpoints } from "../git/Checkpoints.ts"
import { Worktrees } from "../git/Worktrees.ts"
import { Reactor } from "../lifecycle/Reactor.ts"
import { Actor } from "../platform/Changes.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { RunDir } from "./RunDir.ts"
import { RunRepo } from "./RunRepo.ts"
import { Runs } from "./Runs.ts"
import { boardLive, claudeResult, ended, getTask as get, notices as baseNotices, output, send, some } from "./tests/helpers.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const notices = (id: TaskId) => baseNotices(id, true)
const update = (t: Task, status: Task["status"]) => Effect.flatMap(Tasks, (tasks) => tasks.update(t.id, { status }, Actor.user))
const nth = <A>(list: ReadonlyArray<A>, i: number): A => {
  const x = list[i]
  if (x === undefined) throw new Error(`no item ${i}`)
  return x
}

const board = (keys: ReadonlyArray<string>) =>
  Effect.gen(function* () {
    const [profile, projects] = [yield* (yield* Profiles).create({ name: "me" }), yield* Projects]
    const out: Array<{ readonly project: Project; readonly repo: string }> = []
    for (const key of keys) {
      const repo = yield* gitRepo
      const made = yield* projects.create({ profile_id: profile.id, name: key.toLowerCase(), key, repo_path: repo, base_branch: "main" })
      out.push({ project: yield* projects.update(made.id, { auto_review: false }), repo })
    }
    return { profile, projects: out }
  }).pipe(Effect.orDie)

const makeSet = (projects: ReadonlyArray<{ readonly project: Project }>, status: "todo" | "in_progress" = "todo") =>
  Effect.gen(function* () {
    const [first, ...rest] = projects
    if (first === undefined) return yield* Effect.die("no projects")
    const lead = yield* (yield* Tasks).create(
      { project_id: first.project.id, title: "API and client", also_in: rest.map((p) => p.project.id), status, start: false },
      Actor.user,
    )
    return { lead, followers: (yield* (yield* TaskRepo).inSet(lead.id)).slice(1) }
  }).pipe(Effect.orDie)

const launchedRun = (task: TaskId) =>
  Effect.gen(function* () {
    yield* (yield* Runs).launched(task)
    yield* (yield* Reactor).idle
    return some(yield* (yield* RunRepo).latest(task))
  })

const claudeLaunch = (task: TaskId) =>
  Effect.gen(function* () {
    const [r, dir] = [yield* launchedRun(task), yield* RunDir]
    const args = (yield* dir.spec(r.id))?.args ?? []
    const addDirs = args.flatMap((a, i) => (args[i - 1] === "--add-dir" ? [a] : []))
    const system = yield* (yield* FileSystem.FileSystem).readFileString(`${dir.path(r.id)}/system-prompt.md`).pipe(Effect.orDie)
    return { run: r, addDirs, system, granted: yield* (yield* RunRepo).granted(r.id) }
  })

const codexLaunch = (task: TaskId) =>
  Effect.gen(function* () {
    const r = yield* launchedRun(task)
    const text = yield* (yield* FileSystem.FileSystem).readFileString(`${(yield* RunDir).path(r.id)}/codex.json`).pipe(Effect.orDie)
    const spec = yield* Schema.decodeEffect(
      Schema.fromJsonString(Schema.Struct({ writable_roots: Schema.Array(Schema.String), developer_instructions: Schema.String })),
    )(text).pipe(Effect.orDie)
    return { run: r, roots: spec.writable_roots, system: spec.developer_instructions, granted: yield* (yield* RunRepo).granted(r.id) }
  })

const leadRun = (lead: Task, granted: ReadonlyArray<Task>) =>
  Effect.gen(function* () {
    const [agent, repo] = [yield* fakeAgent({ task: lead.id }), yield* RunRepo]
    for (const f of granted) yield* repo.grant(agent.run.id, f.id)
    const finish = Effect.gen(function* () {
      yield* output(agent, [claudeResult()])
      yield* ended(agent)
      yield* (yield* Reactor).idle
    })
    return { agent, finish }
  })

describe("a set's lead's launch", () => {
  boardLive("sets up the whole set and is given the worktrees of those in To do; a follower's own run gets none (Claude)", function* () {
    const { projects } = yield* board(["API", "WEB", "DOC"])
    const { lead, followers } = yield* makeSet(projects)
    const [web, doc] = [nth(followers, 0), nth(followers, 1)]
    yield* update(doc, "in_review")

    yield* send(lead.id, "Do it")
    const launch = yield* claudeLaunch(lead.id)
    const [l, w, d] = [yield* get(lead.id), yield* get(web.id), yield* get(doc.id)]
    assert.deepStrictEqual(
      [l, w, d].map((t) => [t.worktree_state, t.branch]),
      [
        ["ready", "ia/api-1-api-and-client"],
        ["ready", "ia/api-1-api-and-client"],
        ["ready", "ia/api-1-api-and-client"],
      ],
    )
    assert.strictEqual(yield* git(w.worktree_path ?? "", ["rev-parse", "--abbrev-ref", "HEAD"]), "ia/api-1-api-and-client")
    assert.deepStrictEqual(launch.granted, [web.id])
    assert.include(launch.addDirs, w.worktree_path ?? "?")
    assert.notInclude(launch.addDirs, d.worktree_path ?? "?")
    assert.include((yield* notices(web.id)).join("\n"), "This task waits in To do while its lead, API-1, works in this worktree")
    for (const snippet of [
      "This task leads a set of tasks across repositories",
      `- WEB-1: project web, repository ${projects[1]?.repo ?? "?"}, worktree ${w.worktree_path ?? "?"} on branch`,
      "To do; given to you for this run",
      "This run was given the worktrees of WEB-1 besides your own",
      "Don't work in the worktrees of DOC-1",
    ]) {
      assert.include(launch.system, snippet)
    }

    yield* send(doc.id, "Fix the client")
    const own = yield* claudeLaunch(doc.id)
    assert.deepStrictEqual([own.granted, own.addDirs.some((a) => a === w.worktree_path || a === l.worktree_path)], [[], false])
    assert.include(own.system, 'Its lead, API-1 ("API and client"), does the set\'s work')
    assert.include(own.system, "Refer anything outside it to the lead with `send_to_task` (task API-1)")
  })

  boardLive(
    "gives a Codex lead the waiting followers' worktrees as writable roots, and a follower none",
    function* () {
      const { profile, projects } = yield* board(["API", "WEB", "DOC"])
      const codex = yield* (yield* AgentConfigs).create({ name: "Codex", agent: "codex" }).pipe(Effect.orDie)
      yield* (yield* Profiles).update(profile.id, { claude_config_ids: [codex.id] }).pipe(Effect.orDie)
      const { lead, followers } = yield* makeSet(projects)
      const [web, doc] = [nth(followers, 0), nth(followers, 1)]
      yield* update(doc, "in_review")

      yield* send(lead.id, "Do it")
      const launch = yield* codexLaunch(lead.id)
      const [w, d] = [yield* get(web.id), yield* get(doc.id)]
      assert.deepStrictEqual(launch.granted, [web.id])
      assert.include(launch.roots, w.worktree_path ?? "?")
      assert.notInclude(launch.roots, d.worktree_path ?? "?")
      const webGit = yield* git(w.worktree_path ?? "?", ["rev-parse", "--path-format=absolute", "--git-common-dir"])
      assert.strictEqual(webGit, `${yield* (yield* FileSystem.FileSystem).realPath(nth(projects, 1).repo).pipe(Effect.orDie)}/.git`)
      assert.include(launch.roots, webGit)
      assert.notInclude(launch.roots, yield* git(d.worktree_path ?? "?", ["rev-parse", "--path-format=absolute", "--git-common-dir"]))
      assert.include(launch.system, "This run was given the worktrees of WEB-1 besides your own")

      yield* send(web.id, "Fix the client")
      const own = yield* codexLaunch(web.id)
      const l = yield* get(lead.id)
      assert.deepStrictEqual([own.granted, own.roots.some((r) => r === d.worktree_path || r === l.worktree_path)], [[], false])
      assert.include(own.system, "Refer anything outside it to the lead with `send_to_task` (task API-1)")
    },
    { exe: "/opt/huntaway/bin/huntaway" },
  )

  boardLive("fails when a follower's worktree can't be set up, its thread saying which", function* () {
    const { projects } = yield* board(["API", "WEB", "OPS"])
    const ops = nth(projects, 2)
    yield* (yield* Projects).update(ops.project.id, { setup_script: "echo broken >&2; exit 3" }).pipe(Effect.orDie)
    const { lead, followers } = yield* makeSet(projects)

    yield* send(lead.id, "Do it")
    const launch = yield* launchedRun(lead.id)
    const l = yield* get(lead.id)
    assert.strictEqual(l.status, "needs_attention")
    assert.include(l.attention_reason ?? "", `OPS-1's worktree (ops, ${ops.repo}) couldn't be set up`)
    assert.include((yield* notices(lead.id)).join("\n"), `Couldn't set up OPS-1's worktree (ops, ${ops.repo})`)
    const o = yield* get(followers[1]?.id ?? lead.id)
    assert.deepStrictEqual([o.status, o.worktree_state, yield* (yield* RunRepo).granted(launch.id)], ["todo", "error", []])
  })
})

describe("while a lead's run has a follower's worktree", () => {
  boardLive("the follower stays in To do: its message waits for the run's end, and a move out of To do is refused", function* () {
    const { projects } = yield* board(["API", "WEB", "DOC", "OPS"])
    const { lead, followers } = yield* makeSet(projects, "in_progress")
    const [web, doc, ops] = [nth(followers, 0), nth(followers, 1), nth(followers, 2)]
    const worktrees = yield* Worktrees
    for (const t of [lead, web, doc, ops]) yield* worktrees.setup(t.id).pipe(Effect.orDie)
    const { finish } = yield* leadRun(lead, [web, ops])

    assert.strictEqual((yield* Effect.flip(worktrees.teardown(web.id, { idle: true, force: true, deleteBranch: false })))._tag, "AgentInWorktree")
    assert.deepStrictEqual([yield* worktrees.agentInWorktree(web.id), yield* worktrees.agentInWorktree(doc.id)], [true, false])
    const rewind = yield* Effect.flip((yield* Checkpoints).rewind(web.id, 1, { conversation: false, branch: false }))
    assert.isTrue(rewind._tag === "RewindRefused" && (rewind.detail ?? "").includes("Its set's lead, API-1, is working in its worktree"), String(rewind))
    assert.strictEqual((yield* send(ops.id, "")).status, "todo")

    const held = yield* send(web.id, "Rename the client's call")
    assert.deepStrictEqual([held.status, held.running, held.queued_message], ["todo", false, "Rename the client's call"])
    assert.include((yield* notices(web.id)).join("\n"), "Queued until API-1's run ends: its lead is working in this task's worktree")
    const refused = yield* Effect.flip(update(web, "in_progress"))
    assert.isTrue(refused._tag === "Invalid" && refused.reason.startsWith("its lead is working in it"), String(refused))
    assert.strictEqual((yield* update(doc, "backlog")).status, "backlog")

    yield* finish
    yield* launchedRun(web.id)
    const w = yield* get(web.id)
    assert.isTrue(w.status !== "todo" && w.status !== "in_review")
    yield* launchedRun(ops.id)
    assert.notStrictEqual((yield* get(ops.id)).status, "todo")
    assert.deepStrictEqual([yield* (yield* TaskRepo).queued(ops.id), yield* worktrees.agentInWorktree(web.id)], [[], false])
    assert.notInclude((yield* notices(ops.id)).join("\n"), "Couldn't send the queued message")
  })

  boardLive("lets go only the tasks it held, each of them waiting for its dependencies as it would have", function* () {
    const { projects } = yield* board(["API", "WEB", "DOC"])
    const { lead, followers } = yield* makeSet(projects, "in_progress")
    const [web, doc] = [nth(followers, 0), nth(followers, 1)]
    const [tasks, worktrees] = [yield* Tasks, yield* Worktrees]
    for (const [f, i] of [
      [web, 1],
      [doc, 2],
    ] as const) {
      const dep = yield* tasks.create({ project_id: nth(projects, i).project.id, title: "Before it", start: false }, Actor.user).pipe(Effect.orDie)
      yield* tasks.update(f.id, { depends_on: [dep.id] }, Actor.user).pipe(Effect.orDie)
    }
    for (const t of [lead, web, doc]) yield* worktrees.setup(t.id).pipe(Effect.orDie)
    const waiting = yield* send(web.id, "")
    assert.deepStrictEqual([waiting.status, waiting.waiting], ["in_progress", true])
    const { finish } = yield* leadRun(lead, [doc])
    assert.deepStrictEqual([(yield* send(doc.id, "")).status, (yield* get(doc.id)).waiting], ["todo", false])

    yield* finish
    const [w, d] = [yield* get(web.id), yield* get(doc.id)]
    assert.deepStrictEqual(
      [w, d].map((t) => [t.status, t.waiting, t.running]),
      [
        ["in_progress", true, false],
        ["in_progress", true, false],
      ],
    )
    for (const t of [web, doc]) assert.isTrue(Option.isNone(yield* (yield* RunRepo).latest(t.id)), t.key)
    assert.include((yield* notices(doc.id)).join("\n"), "Queued until DOC-2 is merged")
  })
})

describe("the end of a lead's run with its work finished", () => {
  boardLive("moves a follower with commits or only uncommitted changes to In review and closes one with neither", function* () {
    const { projects } = yield* board(["API", "WEB", "DOC", "OPS", "CLI"])
    const { lead, followers } = yield* makeSet(projects, "in_progress")
    const [web, doc, ops, cli] = [nth(followers, 0), nth(followers, 1), nth(followers, 2), nth(followers, 3)]
    const [worktrees, fs] = [yield* Worktrees, yield* FileSystem.FileSystem]
    const [w, d] = yield* Effect.forEach([web, doc, ops], (t) => worktrees.setup(t.id).pipe(Effect.orDie), { concurrency: 1 })
    yield* fs.writeFileString(`${w?.worktree_path ?? "?"}/client.ts`, "export {}\n").pipe(Effect.orDie)
    yield* git(w?.worktree_path ?? "?", ["add", "."])
    yield* git(w?.worktree_path ?? "?", ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "client"])
    yield* fs.writeFileString(`${d?.worktree_path ?? "?"}/notes.md`, "the new call\n").pipe(Effect.orDie)
    yield* update(cli, "backlog")

    yield* (yield* leadRun(lead, [web, doc, ops])).finish
    const [l, ...after] = yield* Effect.forEach([lead, web, doc, ops, cli], (t) => get(t.id), { concurrency: 1 })
    assert.strictEqual(l?.status, "in_review")
    assert.deepStrictEqual(
      after.map((t) => [t.key, t.status, t.resolution]),
      [
        ["WEB-1", "in_review", null],
        ["DOC-1", "in_review", null],
        ["OPS-1", "done", "not_done"],
        ["CLI-1", "backlog", null],
      ],
    )
    const said = (yield* notices(lead.id)).join("\n")
    for (const msg of ["Moved WEB-1 to In review", "Moved DOC-1 to In review", "Closed OPS-1 as not done: no changes in this repository"]) {
      assert.include(said, msg)
    }
    assert.include((yield* notices(ops.id)).join("\n"), "Closed as not done when API-1's run ended: no changes in this repository")
  })

  boardLive("moves none of them when it ends any other way", function* () {
    const { projects } = yield* board(["API", "WEB"])
    const { lead, followers } = yield* makeSet(projects, "in_progress")
    const web = nth(followers, 0)
    yield* (yield* Worktrees).setup(web.id).pipe(Effect.orDie)
    const { agent } = yield* leadRun(lead, [web])
    yield* (yield* Runs).stop(lead.id)
    yield* output(agent, [claudeResult("error_during_execution")])
    yield* ended(agent)
    yield* (yield* Reactor).idle
    assert.deepStrictEqual([(yield* get(lead.id)).status, (yield* get(web.id)).status], ["needs_attention", "todo"])
  })
})
