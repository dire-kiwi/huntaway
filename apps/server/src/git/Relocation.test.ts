import { assert, describe, it } from "@effect/vitest"
import { DateTime, Effect, Fiber, FileSystem, Latch } from "effect"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import { TaskId } from "@huntaway/contracts"
import type { Project, ProjectPatch, Task } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { isHistory, Projects } from "../projects/Projects.ts"
import { Git } from "./Git.ts"
import { claudeProjectDir, Relocation } from "./Relocation.ts"
import * as H from "./tests/helpers.ts"
import { Worktrees } from "./Worktrees.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const live = H.makeTest("live", (e) => e.pipe(Effect.scoped, Effect.provide(TestBoard())))
const temp = Effect.flatMap(tempDir, (d) => Effect.flatMap(FileSystem.FileSystem, (f) => f.realPath(d)).pipe(Effect.orDie))
const sibling = (p: string, name: string) => `${p.slice(0, p.lastIndexOf("/"))}/${name}`
const works = (dir: string) => Effect.flatMap(Git, (g) => g.run(dir, ["status", "--short"])).pipe(Effect.map((o) => o.ok))
const repo = (path: string) => H.initRepo(path, undefined, { message: `init ${path}` })
const subInit = (dir: string) => git(dir, ["-c", "protocol.file.allow=always", "submodule", "update", "-q", "--init"])
const getProject = (p: Project) => Effect.flatMap(Projects, (ps) => ps.get(p.id)).pipe(Effect.orDie)
const update = (p: Project, patch: ProjectPatch) => Effect.flatMap(Relocation, (r) => r.update(p.id, patch))
const refusal = (p: Project, patch: ProjectPatch) =>
  Effect.map(Effect.flip(update(p, patch)), (e) =>
    "reason" in e && typeof e.reason === "string" && e._tag === "Invalid" ? e.reason : "detail" in e ? e.detail : e._tag,
  )
const repoRoot = (p: Project) => Effect.flatMap(Projects, (ps) => ps.repoRoot(p.id))
const gitProject = (name: string) =>
  Effect.flatMap(temp, (d) => Effect.andThen(repo(`${d}/${name}`), H.projectOn(`${d}/${name}`, { name, key: "X", base_branch: "master" })))

const projectWithWorktree = (name: string, worktrees: string | null = null) =>
  Effect.gen(function* () {
    let p = yield* gitProject(name)
    if (worktrees !== null) p = yield* H.updateProject(p.id, { worktrees_root: `${p.repo_path}/${worktrees}` })
    return [p, yield* H.setUp((yield* H.makeTask(p)).id).pipe(Effect.orDie)] as const
  })

const conversation = (t: Task, cwd: string) =>
  Effect.gen(function* () {
    const configDir = `${yield* temp}/claude`
    const config = yield* Effect.flatMap(AgentConfigs, (c) => c.create({ name: `Claude ${t.id}`, config_dir: configDir })).pipe(Effect.orDie)
    yield* H.setColumns(t.id, { session_id: "s1", claude_config_id: config.id })
    yield* H.writeFiles(`${configDir}/projects/${claudeProjectDir(cwd)}`, { "s1.jsonl": "{}\n", "s1/subagents/a.jsonl": "{}\n" })
    return configDir
  })

const hasConversation = (configDir: string, cwd: string) =>
  Effect.gen(function* () {
    const dir = `${configDir}/projects/${claudeProjectDir(cwd)}`
    return (yield* H.exists(`${dir}/s1.jsonl`)) && (yield* H.exists(`${dir}/s1/subagents/a.jsonl`))
  })

const repoWithSubmodule = (dir: string, name: string) =>
  Effect.gen(function* () {
    const [lib, main] = [`${dir}/lib`, `${dir}/${name}`]
    yield* repo(lib)
    yield* repo(main)
    yield* H.gits(main, "-c protocol.file.allow=always submodule add -q " + lib + " lib", "commit -q -m lib")
    return main
  })

describe("Relocation", () => {
  it("names Claude's folder for a working folder", () => {
    assert.strictEqual(claudeProjectDir("/home/me/my repo.x"), "-home-me-my-repo-x")
  })

  live("moves the folder and reconnects its worktrees", function* () {
    const [p, t] = yield* projectWithWorktree("os-sandbox")
    const [wt, old, n] = [t.worktree_path ?? "", p.repo_path, sibling(p.repo_path, "omarchy-sandbox")]
    yield* H.mkdir(n)
    assert.include(yield* refusal(p, { repo_path: n, move_repo: true }), "already exists")
    yield* H.remove(n)
    assert.include(yield* refusal(p, { name: "omarchy-sandbox", move_repo: true }), "needs a new repo_path")
    const moved = yield* update(p, { name: "omarchy-sandbox", repo_path: n, move_repo: true })
    H.eq([moved.name, moved.repo_path, yield* H.exists(old), yield* H.isDir(`${n}/.git`), yield* works(wt)], ["omarchy-sandbox", n, false, true, true])
    assert.include(yield* H.read(`${wt}/.git`), n)
  })

  live("points at a folder moved elsewhere", function* () {
    const [p, t] = yield* projectWithWorktree("os-sandbox")
    const [wt, old, n, other] = [t.worktree_path ?? "", p.repo_path, sibling(p.repo_path, "omarchy-sandbox"), sibling(p.repo_path, "other")]
    yield* H.renamePath(old, n)
    assert.isFalse(yield* works(wt))
    yield* repo(other)
    for (const [path, msg] of [
      [other, "doesn't have the task worktree"],
      [sibling(old, "missing"), "isn't a folder"],
      ["relative/path", "absolute"],
    ] as const)
      assert.include(yield* refusal(p, { repo_path: path }), msg)
    assert.deepStrictEqual([(yield* update(p, { repo_path: n })).repo_path, yield* works(wt)], [n, true])
  })

  live("points at a link's target so the link can go", function* () {
    const [p, t] = yield* projectWithWorktree("os-sandbox")
    const [wt, old, n, other] = [t.worktree_path ?? "", p.repo_path, sibling(p.repo_path, "omarchy-sandbox"), sibling(p.repo_path, "other")]
    yield* H.renamePath(old, n)
    yield* H.symlink(n, old)
    assert.isTrue(yield* works(wt))
    yield* repo(other)
    assert.include(yield* refusal(p, { repo_path: other }), "isn't the project's repository")
    assert.include(yield* refusal(p, { repo_path: sibling(other, "elsewhere"), move_repo: true }), "is a link to")
    yield* update(p, { repo_path: n })
    yield* H.remove(old)
    assert.isTrue(yield* works(wt))
  })

  live("copies conversations that ran in the folder, and brings them up to date when moving back", function* () {
    const a = `${yield* temp}/notes`
    let p = yield* H.projectOn(a, { name: "notes", base_branch: null })
    const configDir = yield* conversation(yield* H.makeTask(p, "Write"), a)
    const b = sibling(a, "journal")
    p = yield* update(p, { repo_path: b, move_repo: true })
    assert.isTrue((yield* hasConversation(configDir, b)) && (yield* hasConversation(configDir, a)))
    const at = (dir: string) => `${configDir}/projects/${claudeProjectDir(dir)}`
    const later = DateTime.toDateUtc(DateTime.add(yield* DateTime.now, { minutes: 1 }))
    for (const [f, text] of [
      ["s1.jsonl", '{}\n{"more": 1}\n'],
      ["s1/subagents/a.jsonl", '{"sub": 2}\n'],
      ["s1/subagents/b.jsonl", "{}\n"],
    ] as const) {
      yield* H.write(`${at(b)}/${f}`, text)
      yield* H.utimes(`${at(b)}/${f}`, later)
    }
    yield* update(p, { repo_path: a, move_repo: true })
    H.eq(
      [yield* H.read(`${at(a)}/s1.jsonl`), yield* H.read(`${at(a)}/s1/subagents/a.jsonl`), yield* H.exists(`${at(a)}/s1/subagents/b.jsonl`)],
      ['{}\n{"more": 1}\n', '{"sub": 2}\n', true],
    )
  })

  for (const moveFolder of [true, false]) {
    live(`worktrees inside the folder move with it (${moveFolder ? "moved by the board" : "moved before"})`, function* () {
      const [p0, t0] = yield* projectWithWorktree("os-sandbox", ".worktrees")
      const [oldWt, old, n] = [t0.worktree_path ?? "", p0.repo_path, sibling(p0.repo_path, "omarchy-sandbox")]
      assert.isTrue(oldWt.startsWith(`${old}/.worktrees/`))
      const configDir = yield* conversation(t0, oldWt)
      if (!moveFolder) yield* H.renamePath(old, n)
      const p = yield* update(p0, { repo_path: n, move_repo: moveFolder })
      const wt = `${n}/${oldWt.slice(old.length + 1)}`
      assert.deepStrictEqual(
        [
          p.worktrees_root,
          (yield* H.getTask(t0.id)).worktree_path,
          yield* works(wt),
          (yield* Effect.flatMap(Relocation, (r) => r.worktreeList(n))).has(wt),
          yield* hasConversation(configDir, wt),
          yield* H.exists(old),
        ],
        [`${n}/.worktrees`, wt, true, true, true, false],
      )
    })
  }

  live("tells a moved repository by its history", function* () {
    let p = yield* gitProject("os-sandbox")
    assert.strictEqual((yield* repoRoot(p))?.length, 40)
    const [old, n, other, plain] = [p.repo_path, sibling(p.repo_path, "omarchy-sandbox"), sibling(p.repo_path, "other"), sibling(p.repo_path, "plain")]
    yield* H.renamePath(old, n)
    yield* repo(other)
    yield* H.mkdir(plain)
    assert.include(yield* refusal(p, { repo_path: other }), "none of the commits")
    assert.include(yield* refusal(p, { repo_path: plain }), "isn't a git repository")
    p = yield* update(p, { repo_path: n })
    assert.strictEqual(p.repo_path, n)
    yield* Effect.flatMap(Db, ({ sql }) => sql`UPDATE projects SET repo_root = NULL WHERE id = ${p.id}`).pipe(Effect.orDie)
    yield* H.renamePath(n, old)
    assert.include(yield* refusal(p, { repo_path: old }), "can't tell")
    yield* H.renamePath(old, n)
    yield* Effect.flatMap(Projects, (ps) => ps.recordFingerprints)
    assert.isTrue(isHistory(yield* repoRoot(p)))
    yield* H.renamePath(n, old)
    p = yield* update(p, { repo_path: old })
    yield* H.renamePath(old, n)
    const empty = sibling(old, "empty")
    yield* H.mkdir(empty)
    yield* git(empty, ["init", "-q"])
    assert.include(yield* refusal(p, { repo_path: empty }), "has no commits")
  })

  live("tells a moved shallow clone once its history is fetched", function* () {
    const dir = yield* temp
    const upstream = yield* repo(`${dir}/upstream`)
    for (const n of [1, 2, 3]) yield* git(upstream, ["commit", "-q", "--allow-empty", "-m", `commit ${n}`])
    const old = `${dir}/shallow`
    yield* git(upstream, ["clone", "-q", "--depth", "1", `file://${upstream}`, old])
    const p = yield* H.projectOn(old, { name: "s", key: "X" })
    const n = sibling(old, "unshallowed")
    yield* H.renamePath(old, n)
    yield* git(n, ["fetch", "-q", "--unshallow"])
    assert.notStrictEqual(yield* Effect.flatMap(Projects, (ps) => ps.fingerprint(n)), yield* repoRoot(p))
    assert.strictEqual((yield* update(p, { repo_path: n })).repo_path, n)
  })

  live("a repository without commits yet is no proof", function* () {
    const old = yield* H.initRepo(`${yield* temp}/fresh`, undefined, { commit: false })
    const p = yield* H.projectOn(old, { name: "fresh", base_branch: null })
    assert.strictEqual(yield* repoRoot(p), "git")
    yield* git(old, ["commit", "-q", "--allow-empty", "-m", "first"])
    const [n, other] = [sibling(old, "moved"), sibling(old, "other")]
    yield* repo(other)
    yield* H.renamePath(old, n)
    assert.include(yield* refusal(p, { repo_path: other }), "can't tell")
    yield* H.renamePath(n, old)
    yield* Effect.flatMap(Projects, (ps) => ps.recordFingerprints)
    assert.isTrue(isHistory(yield* repoRoot(p)))
    yield* H.renamePath(old, n)
    assert.include(yield* refusal(p, { repo_path: other }), "none of the commits")
    yield* update(p, { repo_path: n })
  })

  live("a folder that wasn't a repository is no proof", function* () {
    const old = `${yield* temp}/notes`
    yield* H.mkdir(old)
    const p = yield* H.projectOn(old, { name: "notes" })
    assert.strictEqual(yield* repoRoot(p), "")
    yield* H.initRepo(old, undefined, { message: "first" })
    const [n, other, plain] = [sibling(old, "moved"), sibling(old, "other"), sibling(old, "plain")]
    yield* H.renamePath(old, n)
    yield* repo(other)
    yield* H.mkdir(plain)
    for (const wrong of [other, plain]) assert.include(yield* refusal(p, { repo_path: wrong }), "can't tell")
    yield* H.renamePath(n, old)
    yield* H.setUp((yield* H.makeTask(p)).id).pipe(Effect.orDie)
    assert.isTrue(isHistory(yield* repoRoot(p)))
  })

  live("knows a worktree repaired before the board was told", function* () {
    const [p, t] = yield* projectWithWorktree("os-sandbox", ".worktrees")
    const [oldWt, old, n] = [t.worktree_path ?? "", p.repo_path, sibling(p.repo_path, "omarchy-sandbox")]
    yield* H.renamePath(old, n)
    const wt = `${n}/${oldWt.slice(old.length + 1)}`
    yield* git(n, ["worktree", "repair", wt])
    assert.isTrue(yield* works(wt))
    yield* update(p, { repo_path: n })
    assert.strictEqual((yield* H.getTask(t.id)).worktree_path, wt)
  })

  live("copies conversations of removed worktrees to where they come back", function* () {
    const [p0, t0] = yield* projectWithWorktree("os-sandbox", ".worktrees")
    const oldWt = t0.worktree_path ?? ""
    const configDir = yield* conversation(t0, oldWt)
    const t = yield* Effect.flatMap(Worktrees, (w) => w.teardown(t0.id, { force: false, deleteBranch: false })).pipe(Effect.orDie)
    assert.deepStrictEqual([t.worktree_path, t.branch !== null], [null, true])
    const [old, n] = [p0.repo_path, sibling(p0.repo_path, "omarchy-sandbox")]
    const p = yield* update(p0, { repo_path: n, move_repo: true })
    const wt = `${n}/${oldWt.slice(old.length + 1)}`
    assert.isTrue(yield* hasConversation(configDir, wt))
    yield* update(p, { key: "Y" })
    assert.strictEqual((yield* H.setUp(t.id).pipe(Effect.orDie)).worktree_path, wt)
  })

  live("another checkout of the repository isn't the folder", function* () {
    const [p, t] = yield* projectWithWorktree("os-sandbox", ".worktrees")
    const checkout = sibling(p.repo_path, "checkout")
    yield* git(p.repo_path, ["worktree", "add", "-q", "-b", "other", checkout])
    assert.include(yield* refusal(p, { repo_path: checkout }), "still at")
    assert.deepStrictEqual([(yield* H.getTask(t.id)).worktree_path, (yield* getProject(p)).worktrees_root], [t.worktree_path, p.worktrees_root])
  })

  live("a folder another project uses isn't moved", function* () {
    const [p] = yield* projectWithWorktree("shared")
    const other = yield* H.projectOn(`${p.repo_path}/api`, { name: "api", key: "Y", profile_id: p.profile_id })
    const n = sibling(p.repo_path, "moved")
    assert.include(yield* refusal(p, { repo_path: n, move_repo: true }), "also the folder of project api")
    assert.deepStrictEqual([yield* H.exists(p.repo_path), yield* H.exists(n)], [true, false])
    yield* Effect.flatMap(Db, ({ sql }) => sql`UPDATE projects SET repo_path = '/elsewhere' WHERE id = ${other.id}`).pipe(Effect.orDie)
    yield* update(p, { repo_path: n, move_repo: true })
    assert.isTrue(yield* H.exists(n))
  })

  live("copies a review thread's conversation from the worktree it reviewed", function* () {
    const [p, t] = yield* projectWithWorktree("os-sandbox", ".worktrees")
    const oldWt = t.worktree_path ?? ""
    yield* Effect.flatMap(
      Db,
      ({ sql }) =>
        sql`INSERT INTO tasks ${sql.insert({ id: "review-1", profile_id: p.profile_id, project_id: p.id, kind: "review", parent_id: t.id, title: "Review of X-1", last_activity_at: "", created_at: "", updated_at: "" })}`,
    ).pipe(Effect.orDie)
    const configDir = yield* conversation(yield* H.getTask(TaskId.make("review-1")), oldWt)
    const [old, n] = [p.repo_path, sibling(p.repo_path, "omarchy-sandbox")]
    yield* update(p, { repo_path: n, move_repo: true })
    assert.isTrue(yield* hasConversation(configDir, `${n}/${oldWt.slice(old.length + 1)}`))
  })

  live("a change that can't be stored leaves the folder where it is", function* () {
    const [p, t] = yield* projectWithWorktree("os-sandbox")
    const [old, n] = [p.repo_path, sibling(p.repo_path, "omarchy-sandbox")]
    assert.include(yield* refusal(p, { repo_path: n, move_repo: true, review_rounds: 99 }), "review_rounds")
    const after = yield* getProject(p)
    H.eq(
      [yield* H.isDir(old), yield* H.exists(n), after.repo_path, after.review_rounds, yield* works(t.worktree_path ?? "")],
      [true, false, p.repo_path, p.review_rounds, true],
    )
  })

  live("a key taken while the folder moves isn't taken twice, and a rename meanwhile keeps every old key", function* () {
    const [p] = yield* projectWithWorktree("os-sandbox")
    const q = yield* H.projectOn(`${yield* temp}/q`, { name: "q", key: "Q", base_branch: null, profile_id: p.profile_id })
    const n = sibling(p.repo_path, "omarchy-sandbox")
    const [moving, taking] = yield* Effect.all(
      [Effect.result(update(p, { repo_path: n, move_repo: true, key: "NEW" })), Effect.result(update(q, { key: "NEW" }))],
      { concurrency: 2 },
    )
    const keys = [moving._tag === "Success" ? moving.success.key : null, taking._tag === "Success" ? taking.success.key : null]
    assert.strictEqual(keys.filter((k) => k === "NEW").length, 1, String(keys))
    const at = (yield* getProject(p)).repo_path
    assert.include(moving._tag === "Success" ? [n] : [p.repo_path, n], at)
    assert.isTrue(yield* H.isDir(at))
    const r = yield* H.projectOn(yield* repo(`${yield* temp}/renamed`), { name: "renamed", key: "R", profile_id: p.profile_id })
    const m = sibling(r.repo_path, "renamed-too")
    yield* Effect.all([update(r, { repo_path: m, move_repo: true, key: "NEW2" }), update(r, { key: "MIDDLE" })], { concurrency: 2 })
    const now = yield* getProject(r)
    assert.deepStrictEqual([[...now.former_keys, now.key].toSorted(), now.repo_path], [["MIDDLE", "NEW2", "R"], m])
  })

  live("submodules checked out in worktrees keep working", function* () {
    const old = yield* repoWithSubmodule(yield* temp, "os-sandbox")
    const p = yield* H.projectOn(old, { name: "os" })
    const wt = (yield* H.setUp((yield* H.makeTask(p)).id).pipe(Effect.orDie)).worktree_path ?? ""
    yield* subInit(wt)
    assert.isTrue(yield* works(`${wt}/lib`))
    const n = sibling(old, "omarchy-sandbox")
    yield* update(p, { repo_path: n, move_repo: true })
    for (const d of [wt, `${wt}/lib`, `${n}/lib`]) assert.isTrue(yield* works(d), d)
    assert.isTrue((yield* H.read(`${n}/lib/.git`)).startsWith("gitdir: .."))
  })

  live("submodules of a project that is a linked checkout keep working", function* () {
    const dir = yield* temp
    const main = yield* repoWithSubmodule(dir, "main")
    const old = `${dir}/linked-old`
    yield* git(main, ["worktree", "add", "-q", "-b", "linked", old])
    yield* subInit(old)
    const p = yield* H.updateProject((yield* H.projectOn(old, { name: "linked", base_branch: "linked" })).id, { worktrees_root: `${old}/.worktrees` })
    let wt = (yield* H.setUp((yield* H.makeTask(p)).id).pipe(Effect.orDie)).worktree_path ?? ""
    yield* subInit(wt)
    const n = sibling(old, "linked-new")
    yield* update(p, { repo_path: n, move_repo: true })
    wt = `${n}/${wt.slice(old.length + 1)}`
    for (const d of [n, `${n}/lib`, wt, `${wt}/lib`, main, `${main}/lib`]) assert.isTrue(yield* works(d), d)
  })

  live("agents start once the folder has moved", function* () {
    const [p] = yield* projectWithWorktree("os-sandbox")
    const relocation = yield* Relocation
    const n = sibling(p.repo_path, "omarchy-sandbox")
    const [held, release] = [yield* Latch.make(false), yield* Latch.make(false)]
    const holder = yield* Effect.forkChild((yield* KeyedLock).withLock(["project", p.id])(Effect.andThen(held.open, release.await)))
    yield* held.await
    const moving = yield* Effect.forkChild(update(p, { repo_path: n, move_repo: true }))
    while (!(yield* relocation.isMoving(p.id))) yield* Effect.yieldNow
    const starting = yield* Effect.forkChild(Effect.andThen(relocation.settled(p.id), getProject(p)))
    yield* release.open
    yield* Fiber.join(holder)
    yield* Fiber.join(moving)
    assert.strictEqual((yield* Fiber.join(starting)).repo_path, n)
  })

  live("a worktree being set up keeps the folder where it is", function* () {
    const [p] = yield* projectWithWorktree("os-sandbox", ".worktrees")
    const signals = yield* temp
    yield* H.sh("mkfifo", [`${signals}/started`, `${signals}/go`])
    yield* H.updateProject(p.id, { setup_script: `echo > ${signals}/started; read x < ${signals}/go` })
    const t = yield* H.makeTask(p, "Another")
    const n = sibling(p.repo_path, "omarchy-sandbox")
    const setup = yield* Effect.forkChild(H.setUp(t.id).pipe(Effect.orDie))
    yield* H.read(`${signals}/started`)
    assert.include(yield* refusal(p, { repo_path: n, move_repo: true }), "being set up")
    yield* H.write(`${signals}/go`, "go\n")
    let wt = (yield* Fiber.join(setup)).worktree_path ?? ""
    assert.isTrue(wt.startsWith(p.repo_path) && (yield* works(wt)))
    yield* update(p, { repo_path: n, move_repo: true })
    wt = (yield* H.getTask(t.id)).worktree_path ?? ""
    assert.isTrue(wt.startsWith(n) && (yield* works(wt)))
  })

  live("links are moved with the repository, even once out of the setting", function* () {
    const dir = yield* temp
    const old = yield* H.initRepo(`${dir}/repo`, { ".gitignore": "node_modules\n" })
    yield* H.write(`${old}/node_modules/pkg/index.js`, "module")
    let p = yield* H.updateProject((yield* H.projectOn(old, { name: "repo" })).id, { link_folders: "node_modules" })
    const wt = (yield* H.setUp((yield* H.makeTask(p)).id).pipe(Effect.orDie)).worktree_path ?? ""
    assert.strictEqual(yield* H.readLink(`${wt}/node_modules`), `${old}/node_modules`)
    p = yield* H.updateProject(p.id, { link_folders: "" })
    const moved = `${dir}/moved`
    yield* update(p, { repo_path: moved, move_repo: true })
    assert.deepStrictEqual([yield* H.readLink(`${wt}/node_modules`), yield* H.read(`${wt}/node_modules/pkg/index.js`)], [`${moved}/node_modules`, "module"])
  })

  live("records a project's fingerprint once its folder is a repository, only where it still is", function* () {
    const old = `${yield* temp}/later`
    yield* H.mkdir(old)
    const p = yield* H.projectOn(old, { name: "later", base_branch: null })
    const projects = yield* Projects
    yield* projects.recordFingerprints
    assert.strictEqual(yield* repoRoot(p), "")
    yield* repo(old)
    yield* projects.recordFingerprints
    const root = yield* repoRoot(p)
    assert.isTrue(isHistory(root))
    yield* git(old, ["commit", "-q", "--allow-empty", "--amend", "-m", "other"])
    yield* projects.recordFingerprints
    assert.strictEqual(yield* repoRoot(p), root)
  })
})
