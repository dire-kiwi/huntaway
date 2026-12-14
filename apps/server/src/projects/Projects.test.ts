import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Fiber, FileSystem, Stream } from "effect"
import type { Layer, Scope } from "effect"
import { AgentConfigId, ProfileId } from "@huntaway/contracts"
import type { Project, ProjectPatch, Reviewer } from "@huntaway/contracts"
import { git, gitRepo, tempDir, TestBoard } from "@huntaway/testing"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { removeUnusedDir } from "../profiles/dataFolders.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { checkKey, deriveKey, formerKeysAfter, newProjectKey } from "./keys.ts"
import { Projects } from "./Projects.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const reviewer = (fields: Partial<Reviewer> = {}): Reviewer => Object.assign({ claude_config_id: null, model: null, effort: null }, fields)
const tag = <A, E extends { readonly _tag: string }>(effect: Effect.Effect<A, E>) => Effect.map(Effect.flip(effect), (e) => e._tag)
const reason = <A, E extends { readonly _tag: string }>(effect: Effect.Effect<A, E>) =>
  Effect.map(Effect.flip(effect), (e) => ("reason" in e && typeof e.reason === "string" ? e.reason : e._tag))
const names = (rows: ReadonlyArray<Project>) => rows.map((p) => p.name)
type BoardR = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const live = <A, E>(name: string, body: Effect.Effect<A, E, BoardR>) => it.live(name, () => body.pipe(Effect.scoped, Effect.provide(TestBoard())))

const setup = Effect.gen(function* () {
  const [projects, profile, dir] = [yield* Projects, yield* (yield* Profiles).create({ name: "p" }), yield* tempDir]
  const make = (name: string) => projects.create({ profile_id: profile.id, name, repo_path: `${dir}/${name}` })
  return { projects, profile, dir, make }
})

const insertTask = (id: string, project: Project) =>
  Effect.flatMap(
    Db,
    ({ sql }) =>
      sql`INSERT INTO tasks ${sql.insert({ id, profile_id: project.profile_id, project_id: project.id, title: id, last_activity_at: "", created_at: "", updated_at: "" })}`,
  ).pipe(Effect.orDie)

describe("project keys", () => {
  it("are derived from the name", () => {
    eq(["omarchy sandbox", "Huntaway", "a b c d", "", "--", "x"].map(deriveKey), ["OS", "HUN", "ABC", "T", "T", "X"])
  })

  it.effect("are the project's alone, former keys included", () =>
    Effect.gen(function* () {
      const projects = [
        { id: "os", name: "omarchy-sandbox", key: "OMS", former_keys: ["OS"] },
        { id: "web", name: "web", key: "WEB", former_keys: [] },
      ]
      for (const [id, key, expected] of [
        ["os", "WEB", 'the project "web" already has the key WEB'],
        ["os", "O-S", "the key must be 1 to 10 letters or digits"],
        ["os", "ABCDEFGHIJK", "the key must be 1 to 10 letters or digits"],
        ["web", "os", `the key os was the project "omarchy-sandbox"'s, and its old task keys still use it`],
        [null, "A", "the key A is used by the assistant; pick another"],
      ] as const)
        assert.strictEqual(yield* reason(checkKey(projects, id, key)), expected)
      eq([yield* checkKey(projects, "os", "OS"), newProjectKey(projects, "Oms"), newProjectKey(projects, "G")], ["OS", "OMS2", "GP"])
      eq(
        [formerKeysAfter({ key: "OMS", former_keys: ["OS"] }, "OSX"), formerKeysAfter({ key: "OSX", former_keys: ["OS", "OMS"] }, "OS")],
        [
          ["OS", "OMS"],
          ["OMS", "OSX"],
        ],
      )
    }),
  )
})

describe("Projects", () => {
  live(
    "a folder's move and the write that records it aren't cut in two when the caller goes",
    Effect.gen(function* () {
      const [{ projects, dir, make }, fs, renamed] = [yield* setup, yield* FileSystem.FileSystem, yield* Deferred.make<void>()]
      const p = yield* make("before")
      const to = `${dir}/after`
      const move = () =>
        Effect.gen(function* () {
          yield* fs.rename(p.repo_path, to)
          yield* Deferred.succeed(renamed, undefined)
          yield* Effect.sleep("200 millis")
          return { repo_path: to, worktrees_root: null, scratch_path: null, repo_root: yield* projects.fingerprint(to) }
        })
      const fiber = yield* Effect.forkChild(projects.relocate(p.id, { repo_path: to, move_repo: true }, move), { startImmediately: true })
      yield* Deferred.await(renamed)
      yield* Fiber.interrupt(fiber)
      assert.strictEqual((yield* projects.get(p.id)).repo_path, to)
    }),
  )

  live(
    "creates projects on git repos, initializes missing absolute dirs, leaves existing dirs, and refreshes git facts",
    Effect.gen(function* () {
      const [fs, dataDir, { projects, profile, dir }] = [yield* FileSystem.FileSystem, yield* DataDir, yield* setup]
      const [repo, watch] = [yield* gitRepo, yield* (yield* Events).watch(undefined)]
      const p = yield* projects.create({ profile_id: profile.id, repo_path: repo })
      eq([p.base_branch, p.is_git, p.has_commits, p.use_worktrees, p.key], ["main", true, true, true, deriveKey(p.name)])
      eq([p.repo_path, p.scratch_path, yield* fs.exists(p.scratch_path)], [yield* fs.realPath(repo), `${dataDir.projectDir(p.id)}/scratch`, true])
      const [row] = yield* (yield* Db).sql<{ readonly repo_root: string }>`SELECT repo_root FROM projects WHERE id = ${p.id}`.pipe(Effect.orDie)
      assert.strictEqual(row?.repo_root, yield* git(repo, ["rev-list", "--max-parents=0", "HEAD"]))
      const [event] = yield* watch.live.pipe(Stream.take(1), Stream.runCollect)
      eq(event?.type === "project" ? event.project : null, p)

      const c = yield* projects.create({ profile_id: profile.id, repo_path: `${dir}/new/folder`, key: " nf " })
      eq([c.name, c.key, c.is_git, c.has_commits, c.base_branch], ["folder", "NF", true, true, "main"])
      eq(yield* fs.readFileString(`${c.repo_path}/README.md`), "# folder\n")
      eq([yield* git(c.repo_path, ["log", "--format=%s", "main"]), yield* git(c.repo_path, ["status", "--porcelain"])], ["Initial commit", ""])
      const named = yield* projects.create({ profile_id: profile.id, name: "Kiwi", repo_path: `${dir}/kiwi`, base_branch: "trunk" })
      eq([named.base_branch, yield* git(named.repo_path, ["symbolic-ref", "--short", "HEAD"])], ["trunk", "trunk"])
      eq(yield* fs.readFileString(`${named.repo_path}/README.md`), "# Kiwi\n")
      eq(yield* tag(projects.create({ profile_id: profile.id, repo_path: "relative/missing" })), "Invalid")
      eq(yield* tag(projects.create({ profile_id: ProfileId.make("nope"), repo_path: dir })), "ProfileNotFound")
      eq(
        [yield* tag(projects.create({ profile_id: profile.id, repo_path: `${dir}/bad`, base_branch: "no..pe" })), yield* fs.exists(`${dir}/bad`)],
        ["Invalid", false],
      )

      yield* fs.makeDirectory(`${dir}/plain`)
      const plain = yield* projects.create({ profile_id: profile.id, repo_path: `${dir}/plain` })
      eq([plain.is_git, plain.has_commits, plain.base_branch, yield* fs.exists(`${plain.repo_path}/README.md`)], [false, false, null, false])
      yield* git(plain.repo_path, ["init", "-q", "-b", "trunk"])
      eq(yield* Effect.map(projects.refreshGit(plain.id), (q) => [q.is_git, q.has_commits]), [true, false])
      yield* git(plain.repo_path, ["commit", "-q", "--allow-empty", "-m", "first"])
      eq(yield* Effect.map(projects.refreshGit(plain.id), (q) => [q.is_git, q.has_commits]), [true, true])
    }),
  )

  live(
    "the git sweep reads again the folders not ready for worktrees, or every project's, and says what changed",
    Effect.gen(function* () {
      const [{ projects, profile, dir }, fs] = [yield* setup, yield* FileSystem.FileSystem]
      yield* fs.makeDirectory(`${dir}/later`)
      yield* fs.makeDirectory(`${dir}/plain`)
      const later = yield* projects.create({ profile_id: profile.id, repo_path: `${dir}/later` })
      const plain = yield* projects.create({ profile_id: profile.id, repo_path: `${dir}/plain`, use_worktrees: false })
      for (const p of [later, plain]) {
        yield* git(p.repo_path, ["init", "-q"])
        yield* git(p.repo_path, ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"])
      }
      const facts = (p: Project) => Effect.map(projects.get(p.id), (q) => [q.is_git, q.has_commits])
      const watch = yield* (yield* Events).watch(undefined)
      yield* projects.refreshGits("unready")
      eq(yield* facts(later), [true, true])
      eq(yield* facts(plain), [false, false])
      const [event] = yield* watch.live.pipe(Stream.take(1), Stream.runCollect)
      eq(event?.type === "project" ? [event.project.id, event.project.is_git] : null, [later.id, true])
      yield* projects.refreshGits("all")
      eq(yield* facts(plain), [true, true])
    }),
  )

  live(
    "enforces unique keys, keeps former keys on rename, and handles concurrent key updates",
    Effect.gen(function* () {
      const { projects, profile, dir, make } = yield* setup
      assert.strictEqual(
        yield* reason(projects.create({ profile_id: profile.id, name: "Apps", key: "A", repo_path: dir })),
        "the key A is used by the assistant; pick another",
      )
      const [first, second] = [yield* make("Oms"), yield* make("oms")]
      eq([first.key, second.key], ["OMS", "OMS2"])
      assert.strictEqual(yield* reason(projects.create({ profile_id: profile.id, repo_path: dir, key: "oms" })), 'the project "Oms" already has the key OMS')

      const [os, web] = [yield* projects.create({ profile_id: profile.id, name: "os", key: "OS", repo_path: `${dir}/os` }), yield* make("web")]
      const v = yield* projects.update(os.id, { name: " omarchy-sandbox ", key: "omsx" })
      eq([v.name, v.key, v.former_keys], ["omarchy-sandbox", "OMSX", ["OS"]])
      assert.strictEqual(yield* reason(projects.update(os.id, { key: "WEB" })), 'the project "web" already has the key WEB')
      assert.strictEqual(yield* reason(projects.update(os.id, { name: "  " })), "name can't be blank")
      eq((yield* projects.update(os.id, { key: "OSX" })).former_keys, ["OS", "OMSX"])
      eq((yield* projects.update(os.id, { key: "OS" })).former_keys, ["OMSX", "OSX"])
      assert.strictEqual(
        yield* reason(projects.update(web.id, { key: "OMSX" })),
        `the key OMSX was the project "omarchy-sandbox"'s, and its old task keys still use it`,
      )
      assert.strictEqual(
        yield* reason(projects.create({ profile_id: profile.id, name: "x", repo_path: dir, key: "OSX" })),
        `the key OSX was the project "omarchy-sandbox"'s, and its old task keys still use it`,
      )

      const [p, q] = [yield* make("x"), yield* make("q")]
      const both = yield* Effect.all([Effect.result(projects.update(p.id, { key: "NEW" })), Effect.result(projects.update(q.id, { key: "NEW" }))], {
        concurrency: 2,
      })
      eq(both.map((r) => r._tag).toSorted(), ["Failure", "Success"])
      yield* Effect.all([projects.update(p.id, { key: "ONE" }), projects.update(p.id, { key: "TWO" })], { concurrency: 2 })
      const now = yield* projects.get(p.id)
      assert.includeMembers([...now.former_keys, now.key], ["X", "ONE", "TWO"])
    }),
  )

  live(
    "updates scripts, models, pull requests, groups, status scripts, worktree settings, and refuses relocation",
    Effect.gen(function* () {
      const { projects, profile, dir, make } = yield* setup
      const p = yield* make("x")
      const set = (patch: ProjectPatch) => projects.update(p.id, patch)
      eq([p.pull_requests, p.watch_pull_requests, p.group_name, p.status_scripts], [true, "failures", null, {}])
      let back = yield* set({ setup_script: "make", model: " haiku ", output_style: " Explanatory " })
      eq([back.setup_script, back.model, back.output_style], ["make", "haiku", "Explanatory"])
      back = yield* set({ setup_script: null, status_script: null, model: "", output_style: " " })
      eq([back.setup_script, back.status_script, back.model, back.output_style], ["", "", null, null])
      back = yield* set({ start_prompt: "  Go.  ", review_prompt: " " })
      eq([back.start_prompt, back.review_prompt], ["Go.", null])
      assert.isFalse((yield* set({ pull_requests: false })).pull_requests)
      for (const mode of ["off", "all", "failures"] as const) assert.strictEqual((yield* set({ watch_pull_requests: mode })).watch_pull_requests, mode)
      eq(yield* tag(set({ pr_preview_url: "https://x.example" })), "Invalid")
      eq((yield* set({ pr_preview_url: " https://pr-{pr}.example " })).pr_preview_url, "https://pr-{pr}.example")
      eq((yield* set({ pr_preview_url: "" })).pr_preview_url, null)
      eq([(yield* set({ group_name: "  Work  " })).group_name, (yield* set({ group_name: " " })).group_name], ["Work", null])
      yield* set({ group_name: "Work" })
      eq([(yield* set({ group_name: null })).group_name, yield* tag(set({ group_name: "x".repeat(101) }))], [null, "Invalid"])
      eq((yield* set({ status_scripts: { done: "make clean", todo: "  " } })).status_scripts, { done: "make clean" })
      eq([(yield* projects.get(p.id)).status_scripts, (yield* set({ status_scripts: null })).status_scripts], [{ done: "make clean" }, {}])
      assert.strictEqual((yield* set({ copy_files: " .env\n# note\n!secret \n", link_folders: "node_modules/\n" })).copy_files, ".env\n# note\n!secret")
      for (const bad of [{ copy_files: "../up" }, ...["/abs", "~/x", "a/.git", "./"].map((link_folders) => ({ link_folders }))])
        assert.strictEqual(yield* tag(set(bad)), "Invalid")
      eq((yield* set({ link_folders: null })).link_folders, "")
      eq(yield* tag(set({ repo_path: `${dir}/y`, move_repo: true })), "Invalid")
      eq((yield* set({ repo_path: p.repo_path, name: "z" })).name, "z")

      const g = yield* projects.create({ profile_id: profile.id, repo_path: yield* gitRepo })
      const gdir = g.repo_path
      const base = gdir.slice(gdir.lastIndexOf("/") + 1)
      for (const patch of [
        ...["worktrees", "./w", gdir, `${gdir}/`, `${gdir}/../${base}`, " "].map((worktrees_root) => ({ worktrees_root })),
        ...["a..b", "-x", "@{-1}", "with space", "main.lock"].map((base_branch) => ({ base_branch })),
      ])
        assert.strictEqual(yield* tag(projects.update(g.id, patch)), "Invalid")
      const kept = yield* projects.get(g.id)
      eq([kept.worktrees_root, kept.base_branch], [g.worktrees_root, "main"])
      const updated = yield* projects.update(g.id, { worktrees_root: `${gdir}/.worktrees`, base_branch: " feature/x " })
      eq([updated.worktrees_root, updated.base_branch], [`${gdir}/.worktrees`, "feature/x"])
      eq(
        [
          (yield* projects.update(g.id, { base_branch: "" })).base_branch,
          yield* tag(projects.create({ profile_id: profile.id, name: "y", repo_path: gdir, key: "Y", base_branch: "no..pe" })),
        ],
        [null, "Invalid"],
      )
    }),
  )

  live(
    "archives projects, not while one of their agents runs",
    Effect.gen(function* () {
      const [{ projects, profile, make }, { sql }] = [yield* setup, yield* Db]
      const p = yield* make("x")
      yield* make("y")
      const listed = (archived: boolean) => Effect.map(projects.list(profile.id, archived), names)
      eq([yield* listed(false), yield* listed(true)], [["x", "y"], []])
      yield* insertTask("t", p)
      yield* sql`UPDATE tasks SET running = 1`.pipe(Effect.orDie)
      assert.strictEqual(yield* reason(projects.update(p.id, { archived: true })), "agent_running")
      yield* sql`UPDATE tasks SET running = 0`.pipe(Effect.orDie)
      const archived = (yield* projects.update(p.id, { archived: true })).archived_at
      assert.isNotNull(archived)
      eq([yield* listed(false), yield* listed(true)], [["y"], ["x"]])
      eq([(yield* projects.update(p.id, { archived: true })).archived_at, (yield* projects.update(p.id, { archived: false })).archived_at], [archived, null])
      eq([yield* listed(false), yield* tag(projects.list(ProfileId.make("nope"), false))], [["x", "y"], "ProfileNotFound"])
    }),
  )

  live(
    "have reviewers and summarizers of their own, kept when the profile's config is deleted",
    Effect.gen(function* () {
      const [configs, projects] = [yield* AgentConfigs, yield* Projects]
      const gone = yield* configs.create({ name: "Gone" })
      const profile = yield* (yield* Profiles).create({ name: "work", reviewers: [reviewer({ claude_config_id: gone.id, model: "haiku" })] })
      const p = yield* projects.create({ profile_id: profile.id, name: "x", repo_path: `${yield* tempDir}/x` })
      const set = (patch: ProjectPatch) => projects.update(p.id, patch)
      eq((yield* set({ reviewers: [reviewer()], summarizers: [reviewer({ skills: ["x"] })] })).reviewers, [reviewer()])
      eq((yield* projects.get(p.id)).summarizers, [reviewer({ skills: ["x"] })])
      const back = yield* set({ reviewers: [], summarizers: null })
      eq([back.reviewers, back.summarizers], [[], []])
      yield* configs.delete(gone.id)
      const own = yield* configs.create({ name: "own" })
      eq(
        [
          (yield* set({ reviewers: [reviewer({ claude_config_id: gone.id, model: "sonnet" })] })).reviewers[0]?.model,
          yield* tag(set({ summarizers: [reviewer({ claude_config_id: AgentConfigId.make("nope") })] })),
          yield* tag(set({ reviewers: [reviewer({ skills: ["two words"] })] })),
          (yield* set({ claude_config_ids: [own.id, own.id] })).claude_config_ids,
          (yield* set({ claude_config_ids: [] })).claude_config_ids,
        ],
        ["sonnet", "Invalid", "Invalid", [own.id], null],
      )
    }),
  )

  live(
    "deleting a project deletes its tasks and unshared data folder, never its repo or folders used by another/symlink",
    Effect.gen(function* () {
      const [{ projects, make }, fs, dataDir, { sql }, tmp] = [yield* setup, yield* FileSystem.FileSystem, yield* DataDir, yield* Db, yield* tempDir]
      const p = yield* make("x")
      yield* insertTask("t", p)
      const watch = yield* (yield* Events).watch(undefined)
      yield* projects.delete(p.id)
      const [event] = yield* watch.live.pipe(Stream.take(1), Stream.runCollect)
      eq(event?.type === "project_deleted" ? event.id : null, p.id)
      eq(
        [
          yield* sql`SELECT id FROM tasks`.pipe(Effect.orDie),
          yield* fs.exists(dataDir.projectDir(p.id)),
          yield* fs.exists(p.repo_path),
          yield* tag(projects.delete(p.id)),
        ],
        [[], false, true, "ProjectNotFound"],
      )

      const [a, b] = [yield* make("a"), yield* make("b")]
      yield* projects.update(b.id, { worktrees_root: `${dataDir.projectDir(a.id)}/shared` })
      yield* projects.delete(a.id)
      assert.isTrue(yield* fs.exists(dataDir.projectDir(a.id)))
      yield* projects.delete(b.id)
      assert.isFalse(yield* fs.exists(dataDir.projectDir(b.id)))

      yield* fs.makeDirectory(`${tmp}/real/projects/x`, { recursive: true })
      yield* fs.symlink(`${tmp}/real`, `${tmp}/link`)
      const dir = `${tmp}/link/projects/x`
      yield* removeUnusedDir(fs, dir, [`${dir}/worktrees`], "project")
      assert.isTrue(yield* fs.exists(`${tmp}/real/projects/x`))
      yield* removeUnusedDir(fs, dir, [`${tmp}/elsewhere`], "project")
      assert.isFalse(yield* fs.exists(`${tmp}/real/projects/x`))
    }),
  )
})
