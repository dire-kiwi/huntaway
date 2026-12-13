import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Predicate } from "effect"
import type { Layer, Scope } from "effect"
import type { FakeGitHub, FakeGitHubState } from "@huntaway/testing"
import { fakeGitHub, git, tempDir, TestBoard } from "@huntaway/testing"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { GithubRepos } from "./GithubRepos.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

type BoardEnv = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const ME = { host: "github.com", login: "me", token: "tok-me", active: true }
const onBoard = <A, E>(state: FakeGitHubState, body: (fake: FakeGitHub) => Effect.Effect<A, E, BoardEnv>) =>
  Effect.gen(function* () {
    const fake = yield* fakeGitHub({ accounts: [ME], ...state })
    return yield* body(fake).pipe(Effect.provide(TestBoard({ ghBin: fake.bin })))
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer))
const test = <A, E>(name: string, state: FakeGitHubState, body: (fake: FakeGitHub) => Effect.Effect<A, E, BoardEnv>, timeout?: number) =>
  it.live(name, () => onBoard(state, body), timeout)

const fsDo = <A, E>(f: (fs: FileSystem.FileSystem) => Effect.Effect<A, E>) => Effect.flatMap(FileSystem.FileSystem, (fs) => f(fs).pipe(Effect.orDie))
const exists = (p: string) => fsDo((fs) => fs.exists(p))
const read = (p: string) => fsDo((fs) => fs.readFileString(p))
const write = (p: string, text: string) => fsDo((fs) => fs.writeFileString(p, text))
const mkdir = (p: string) => fsDo((fs) => fs.makeDirectory(p, { recursive: true }))
const entries = (p: string) => fsDo((fs) => fs.readDirectory(p))
const said = (e: { readonly message: string }): string =>
  Predicate.hasProperty(e, "detail") && typeof e.detail === "string"
    ? e.detail
    : Predicate.hasProperty(e, "reason") && typeof e.reason === "string"
      ? e.reason
      : e.message
const expectErr = <A, E extends { readonly message: string }, R>(e: Effect.Effect<A, E, R>, sub: string, msg?: string) =>
  Effect.map(Effect.flip(e), (err) => assert.include(said(err), sub, msg))

const sources = (names: ReadonlyArray<string>) =>
  Effect.gen(function* () {
    const [dir, out] = [yield* tempDir, {} as Record<string, string>]
    for (const name of names) {
      const work = `${dir}/${name}`
      yield* mkdir(work)
      yield* write(`${work}/README`, name)
      yield* git(work, ["init", "-q", "-b", "main"])
      yield* git(work, ["add", "-A"])
      yield* git(work, ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"])
      out[name] = work
    }
    return out
  })
const repoAt = (dir: string) =>
  Effect.gen(function* () {
    yield* mkdir(dir)
    yield* git(dir, ["init", "-q", "-b", "main"])
    yield* git(dir, ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"])
  })

describe("GithubRepos", () => {
  it.live("clones repos, cleans up broken checkouts, detects remotes, and deduplicates cloneProject", () =>
    Effect.gen(function* () {
      const src = yield* sources(["r", "checkout-fails", "upstream-fails", "slow"])
      const state: FakeGitHubState = {
        repos: {
          "o/r": { source: src["r"] ?? "" },
          "o/slow": { source: src["slow"] ?? "" },
          "o/checkout-fails": { source: src["checkout-fails"] ?? "", cloneBreaks: "checkout" },
          "o/upstream-fails": { source: src["upstream-fails"] ?? "", cloneBreaks: "after" },
          "o/missing": { cloneFails: "GraphQL: Could not resolve to a Repository with the name 'o/missing'. (repository)" },
          "parent/r": { cloneFails: "no" },
          "o/other": { cloneFails: "not cloned" },
        },
      }
      yield* onBoard(state, (fake) =>
        Effect.gen(function* () {
          const [repos, dir] = [yield* GithubRepos, yield* tempDir]
          const dest = (name: string) => `${dir}/clones/${name}`
          assert.isTrue(yield* repos.clone(null, "o/r", dest("r")))
          eq([yield* read(`${dest("r")}/README`), yield* git(dest("r"), ["remote", "get-url", "origin"])], ["r", "https://github.com/o/r.git"])
          const before = (yield* fake.calls).length
          eq([yield* repos.clone(null, "o/r", dest("r")), (yield* fake.calls).length], [false, before])

          yield* expectErr(repos.clone(null, "o/checkout-fails", dest("checkout")), "checkout failed")
          assert.isFalse(yield* exists(dest("checkout")))
          yield* mkdir(dest("empty"))
          yield* Effect.flip(repos.clone(null, "o/checkout-fails", dest("empty")))
          eq(yield* entries(dest("empty")), [], "the empty folder stays, empty")

          assert.isTrue(yield* repos.clone(null, "o/upstream-fails", dest("upstream")))
          assert.strictEqual(yield* read(`${dest("upstream")}/README`), "upstream-fails")
          yield* expectErr(repos.clone(null, "o/missing", dest("missing")), "Could not resolve")
          yield* write(`${dir}/taken`, "")
          yield* mkdir(dest("full"))
          yield* write(`${dest("full")}/notes.txt`, "mine")
          yield* expectErr(repos.clone(null, "o/r", dest("full")), "already exists")

          const existing = `${dir}/existing`
          yield* repoAt(existing)
          yield* mkdir(`${existing}/sub`)
          yield* write(`${existing}/sub/f`, "x")
          yield* git(existing, ["remote", "add", "upstream", "git@github.com:parent/r.git"])
          yield* git(existing, ["remote", "add", "origin", "https://github.com/O/R.git"])
          eq([yield* repos.clone(null, "o/r", existing), yield* repos.clone(null, "parent/r", existing)], [false, false])
          yield* expectErr(repos.clone(null, "o/other", existing), "already exists")
          yield* expectErr(repos.clone("ghe.example.com/me", "o/r", existing), "already exists", "on another host")
          yield* expectErr(repos.clone(null, "o/r", `${existing}/sub`), "already exists", "a folder inside it")

          const profile = yield* (yield* Profiles).create({ name: "p", clone_dir: `${dir}/proj` })
          const p = yield* repos.cloneProject({ profile_id: profile.id, repo: "o/r", key: "rr" })
          eq([p.name, p.key, p.repo_path, yield* read(`${dir}/proj/r/README`)], ["r", "RR", `${dir}/proj/r`, "r"])
          const again = yield* Effect.flip(repos.cloneProject({ profile_id: profile.id, repo: "o/r" }))
          assert.isTrue(again._tag === "Conflict" && said(again).includes('already the project "r"'))
          for (const [req, why] of [
            [{ repo: "o/other", repo_path: `${dir}/other`, key: "RR" }, "already has the key RR"],
            [{ repo: "o/other", repo_path: `${dir}/other`, key: "S" }, "scratch"],
            [{ repo: "nope" }, "OWNER/REPO"],
          ] as const)
            yield* expectErr(repos.cloneProject({ profile_id: profile.id, ...req }), why)
          assert.isFalse(yield* exists(`${dir}/other`))

          yield* mkdir(`${dir}/real`)
          yield* fsDo((fs) => fs.symlink(`${dir}/real`, `${dir}/alias`))
          for (const [given, folder] of [
            ["alias/new/slow", "real/new/slow"],
            ["missing/../alias/other/slow", "real/other/slow"],
          ] as const) {
            const clone = repos.cloneProject({ profile_id: profile.id, repo: "o/slow", repo_path: `${dir}/${given}` })
            const res = yield* Effect.all([Effect.result(clone), Effect.result(clone)], { concurrency: 2 })
            const ok = res.filter((x) => x._tag === "Success")
            const refused = res.flatMap((x) => (x._tag === "Failure" ? [x.failure] : []))
            eq([ok.length, refused[0]?._tag], [1, "Conflict"], given)
            assert.include(refused[0] === undefined ? "" : said(refused[0]), 'already the project "slow"')
            assert.strictEqual((yield* (yield* Projects).list(profile.id, false)).filter((x) => x.repo_path === `${dir}/${folder}`).length, 1, given)
          }
        }),
      )
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  test("creates repositories and projects, rolling back on failure", {}, (fake) =>
    Effect.gen(function* () {
      const [repos, dir] = [yield* GithubRepos, yield* tempDir]
      const created = (key: string) => Effect.map(fake.state, (s) => s.repos?.[key])
      const createCalls = Effect.map(fake.calls, (cs) => cs.filter((c) => c.args[0] === "repo" && c.args[1] === "create").map((c) => c.args.join(" ")))

      const fresh = `${dir}/projects/new`
      eq(yield* repos.create(null, fresh, "o", "new", true), { full_name: "o/new", pushed: false, push_error: null })
      const first = (yield* createCalls)[0] ?? ""
      assert.isTrue(first.includes("repo create o/new --private --source") && !first.includes("--push"))
      eq(
        [yield* exists(`${fresh}/.git`), yield* git(fresh, ["remote", "get-url", "origin"]), (yield* created("o/new"))?.private],
        [true, "https://github.com/o/new.git", true],
      )

      const old = `${dir}/old`
      yield* repoAt(old)
      eq(yield* repos.create(null, old, null, "old", false), { full_name: "me/old", pushed: true, push_error: null })
      const second = (yield* createCalls)[1] ?? ""
      assert.isTrue(second.includes("repo create old --public --source") && second.includes("--push") && (yield* created("me/old"))?.pushed === true)

      yield* fake.update((s) => ({ ...s, pushFails: "remote: Permission denied" }))
      const pf = `${dir}/pf`
      yield* repoAt(pf)
      const made = yield* repos.create(null, pf, "o", "push-fails", true)
      assert.isTrue(!made.pushed && made.full_name === "o/push-fails" && (made.push_error ?? "").includes("Permission denied"))
      yield* fake.update((s) => ({ ...s, pushFails: undefined, createFails: "GraphQL: Name already exists on this account (createRepository)" }))

      yield* expectErr(repos.create(null, `${dir}/gone/fails`, "o", "fails", true), "Name already exists")
      assert.isFalse(yield* exists(`${dir}/gone`))
      const plain = `${dir}/plain`
      yield* mkdir(plain)
      yield* write(`${plain}/f`, "x")
      yield* Effect.flip(repos.create(null, plain, "o", "fails", true))
      eq([yield* exists(`${plain}/.git`), yield* exists(`${plain}/f`)], [false, true])

      const valuable = `${dir}/valuable`
      yield* mkdir(valuable)
      yield* write(`${valuable}/mine.txt`, "keep")
      yield* expectErr(repos.create(null, `${dir}/missing/../valuable`, "o", "fails", true), "Name already exists")
      eq([yield* read(`${valuable}/mine.txt`), yield* exists(`${valuable}/.git`), yield* exists(`${dir}/missing`)], ["keep", false, false])
      yield* expectErr(repos.create(null, `${valuable}/a/b`, "o", "fails", true), "Name already exists")
      eq([yield* exists(`${valuable}/a`), yield* exists(`${valuable}/mine.txt`)], [false, true])

      const broken = `${dir}/broken`
      yield* repoAt(broken)
      yield* fsDo((fs) => fs.rename(`${broken}/.git/HEAD`, `${broken}/.git/HEAD.saved`))
      const calls = (yield* createCalls).length
      for (const fails of [true, false]) {
        yield* fake.update((s) => ({ ...s, createFails: fails ? "GraphQL: Name already exists" : undefined }))
        yield* expectErr(repos.create(null, broken, "o", "x", true), "has a .git that git can't use")
        eq([yield* exists(`${broken}/.git/HEAD.saved`), yield* exists(`${broken}/.git/HEAD`)], [true, false])
      }
      assert.strictEqual((yield* createCalls).length, calls)

      yield* expectErr(repos.create(null, `${old}/not/yet`, null, "yet", true), "is inside the repository")
      assert.isFalse(yield* exists(`${old}/not`))
      yield* expectErr(repos.create(null, old, null, "again", true), "already has a remote called origin")
      yield* mkdir(`${old}/sub`)
      yield* expectErr(repos.create(null, `${old}/sub`, null, "sub", true), "is inside the repository")
      yield* Effect.flip(repos.create(null, `${dir}/bad`, "-o", "bad", true))
      eq([yield* exists(`${dir}/bad`), (yield* createCalls).length], [false, calls])

      const profile = yield* (yield* Profiles).create({ name: "p" })
      const path = (n: string) => `${dir}/proj/${n}`
      const createProj = (b: { readonly repo_path: string; readonly [k: string]: unknown }) =>
        repos.createProject({ profile_id: profile.id, visibility: "private", ...b })
      const p1 = yield* createProj({ repo_path: path("one"), owner: "o", key: "ab" })
      eq([p1.project.name, p1.project.key, p1.github.full_name, yield* exists(`${path("one")}/.git`)], ["one", "AB", "o/one", true])
      assert.include((yield* createCalls).join("\n"), "repo create o/one --private")
      const p2 = yield* createProj({ repo_path: path("two"), repo_name: "other", owner: "o", visibility: "public", name: "Two" })
      eq([p2.project.name, p2.github.full_name], ["Two", "o/other"])
      assert.include((yield* createCalls).join("\n"), "repo create o/other --public")

      const before = (yield* createCalls).length
      for (const [req, why] of [
        [{ repo_path: path("x"), repo_name: "a b" }, "repository's name"],
        [{ repo_path: "x" }, "absolute"],
        [{ repo_path: path("x"), key: "AB" }, "already has the key AB"],
        [{ repo_path: path("one") }, 'already the project "one"'],
      ] as const)
        yield* expectErr(createProj(req), why)
      eq([(yield* createCalls).length, yield* exists(path("x"))], [before, false])
      yield* fake.update((s) => ({ ...s, createFails: "GraphQL: Name already exists on this account (createRepository)" }))
      yield* expectErr(createProj({ repo_path: path("fails") }), "Name already exists")
      eq([yield* exists(path("fails")), (yield* (yield* Projects).list(profile.id, false)).length], [false, 2])
    }),
  )

  it.live("can't run a gh that isn't there", () =>
    Effect.gen(function* () {
      const dir = yield* tempDir
      yield* Effect.gen(function* () {
        const repos = yield* GithubRepos
        yield* expectErr(repos.create(null, `${dir}/no-gh`, null, "x", true), "gh")
        yield* Effect.flip(repos.clone(null, "o/r", `${dir}/no-gh-clone`))
        const list = yield* repos.list(null, null)
        eq([yield* exists(`${dir}/no-gh`), yield* exists(`${dir}/no-gh-clone`), list.repos, list.error === null], [false, false, [], false])
        assert.isNotNull((yield* repos.accounts).error)
      }).pipe(Effect.provide(TestBoard({ ghBin: "/nonexistent/gh" })))
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )

  test(
    "lists the repositories an account can clone, and finds others by name",
    {
      orgs: { me: ["acme"] },
      repos: {
        "me/old": { pushed_at: "2024-01-01T00:00:00Z" },
        "me/website": { pushed_at: "2026-10-01T00:00:00Z", description: "The site", private: true },
        "friend/shared": { pushed_at: "2025-06-01T00:00:00Z", collaborators: ["me"] },
        "acme/tool": { pushed_at: "2026-11-01T00:00:00Z", contributors: ["me"] },
        "acme/website-old": { pushed_at: "2020-01-01T00:00:00Z" },
        "stranger/website": { pushed_at: "2026-11-02T00:00:00Z" },
      },
    },
    () =>
      Effect.gen(function* () {
        const repos = yield* GithubRepos
        const all = yield* repos.list(null, null)
        eq([all.error, all.account, all.repos[1]?.description, all.repos[1]?.private], [null, "me", "The site", true])
        eq(
          all.repos.map((r) => r.full_name),
          ["acme/tool", "me/website", "friend/shared", "me/old"],
        )
        eq((yield* repos.list(null, " website ")).repos.map((r) => r.full_name).toSorted(), ["acme/website-old", "me/website"])
        eq(
          (yield* repos.list(null, "stranger/web")).repos.map((r) => r.full_name),
          ["stranger/website"],
        )
        eq((yield* repos.list(null, "::")).repos, [])
        const other = yield* repos.list("someone", null)
        eq([other.account, other.repos], ["someone", []])
        assert.include(other.error ?? "", "someone")
        eq(yield* repos.accounts, { accounts: [{ account: "me", host: "github.com", login: "me", active: true, ok: true }], error: null })
      }),
    20_000,
  )
})
