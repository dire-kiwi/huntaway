import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Stream } from "effect"
import type { Scope } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { createServer } from "node:net"
import { dashC, extraHeaderResets, gitCredentialConfig, parseAccount } from "@huntaway/shared"
import { fakeGitHub, fakePull, git, tempDir, TestPlatform } from "@huntaway/testing"
import type { FakeGitHub, FakeGitHubState } from "@huntaway/testing"
import { Git } from "../git/Git.ts"
import { GitHubAccess } from "../git/GitHubAccess.ts"
import { DataDir } from "../platform/DataDir.ts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { Gh, MergePoll } from "./Gh.ts"
import type { GhRun } from "./Gh.ts"
import { GitHubAccessLive } from "./GitHubAccessLive.ts"

const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const PLAIN_GIT = { GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" }
const ME = { host: "github.com", login: "me", token: "tok-me" }
const OTHER = { host: "github.com", login: "other", token: "tok-other", active: true }
const GhLive = (overrides: Partial<ServerConfigShape>) =>
  Layer.mergeAll(Gh.layer, GitHubAccessLive.pipe(Layer.provideMerge(Gh.layer))).pipe(Layer.provideMerge(Git.layer), Layer.provideMerge(TestPlatform(overrides)))
type GhEnv = Layer.Success<ReturnType<typeof GhLive>> | Scope.Scope

const withGitHub = <A, E>(state: FakeGitHubState, body: (fake: FakeGitHub) => Effect.Effect<A, E, GhEnv>, overrides: Partial<ServerConfigShape> = {}) =>
  Effect.gen(function* () {
    const fake = yield* fakeGitHub(state)
    return yield* body(fake).pipe(Effect.provide(GhLive({ ghBin: fake.bin, agentEnv: PLAIN_GIT, ...overrides })))
  }).pipe(Effect.provide(NodeServices.layer))
const test = <A, E>(name: string, state: FakeGitHubState, body: (fake: FakeGitHub) => Effect.Effect<A, E, GhEnv>, overrides: Partial<ServerConfigShape> = {}) =>
  it.effect(name, () => withGitHub(state, body, overrides))
const runIn = (cwd: string | null, account: string | null = null, gate: string | null = null): GhRun => ({
  cwd,
  account: account === null ? null : parseAccount(account),
  mergeGate: Effect.succeed(gate),
})
const refusal = <A, R>(effect: Effect.Effect<A, { readonly message: string }, R>) => Effect.map(Effect.flip(effect), (e) => e.message)
const exists = (path: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.exists(path)).pipe(Effect.orDie)
const read = (path: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => fs.readFileString(path)).pipe(Effect.orDie)
const write = (path: string, text: string, mode?: number) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    yield* fs.writeFileString(path, text)
    if (mode !== undefined) yield* fs.chmod(path, mode)
  }).pipe(Effect.orDie)
const gitAll = (cwd: string, cmds: ReadonlyArray<string>) => Effect.forEach(cmds, (c) => git(cwd, c.split(" ")), { concurrency: 1 })
const workAndBare = (dir: string) =>
  Effect.gen(function* () {
    const [bare, work] = [`${dir}/remote.git`, `${dir}/work`]
    yield* git(dir, ["init", "-q", "--bare", bare])
    yield* git(dir, ["init", "-q", "-b", "main", work])
    yield* git(work, ["commit", "-q", "--allow-empty", "-m", "x"])
    return { work, bare }
  })
const fakeSsh = (dir: string, bare: string, log: string) =>
  Effect.as(write(`${dir}/fake-ssh`, `#!/bin/sh\nfor a; do last="$a"; done\necho "$last" >> '${log}'\nexec git receive-pack '${bare}'\n`, 0o755), {
    ...PLAIN_GIT,
    GIT_SSH_COMMAND: `${dir}/fake-ssh`,
    GIT_SSH_VARIANT: "ssh",
  })
const gitWith = (cwd: string, args: ReadonlyArray<string>, env: Readonly<Record<string, string | undefined>>, stdin = "") =>
  Effect.flatMap(ChildProcessSpawner.ChildProcessSpawner, (s) =>
    s.string(ChildProcess.make("git", args, { cwd, env, extendEnv: true, stdin: Stream.make(new TextEncoder().encode(stdin)), stderr: "ignore" })),
  ).pipe(Effect.orDie)

describe("Gh", () => {
  test(
    "acts as the task's account, reads pullRequest via GitHubAccess, and checks help once",
    {
      accounts: [ME, OTHER],
      repos: { "o/r": { pulls: [fakePull({ number: 1, head: "x" }), fakePull({ number: 3, head: "feature", headOid: "abc123" })] } },
      help: {
        "pr view": "USAGE\n  gh pr view [<number> | <url> | <branch>] [flags]\n\nFLAGS\n  -c, --comments   View pull request comments\n",
        "repo edit": "USAGE\n  gh repo edit [<repository>] [flags]\n\nFLAGS\n  -h, --homepage URL   Repository home page URL\n",
      },
    },
    (fake) =>
      Effect.gen(function* () {
        const gh = yield* Gh
        const out = yield* gh.run("pr_view", { pr: "1", repo: "o/r" }, runIn(null, "me"))
        assert.isTrue(!out.failed && out.text.includes('"title": "PR 1"'), out.text)
        const calls = (yield* fake.calls).filter((c) => !c.args.includes("--help"))
        eq(calls[0]?.args, ["auth", "token", "--hostname=github.com", "--user=me"])
        const view = calls[1]
        eq([view?.as, view?.envToken, view?.host, view?.repo, view?.configModes], ["me", false, "github.com", "o/r", ["700", "600"]])
        if (process.platform === "linux") assert.strictEqual(view?.dbus, "disabled:")
        assert.isFalse(yield* exists(view?.configDir ?? "/nonexistent"))

        yield* gh.run("pr_view", { pr: "1", repo: "o/r" }, runIn(null))
        const plain = (yield* fake.calls).at(-1)
        eq([plain?.as, plain?.configDir], ["other", null])
        assert.include(
          yield* refusal(gh.run("pr_view", { pr: "1", repo: "o/r" }, runIn(null, "nobody"))),
          "the GitHub account nobody isn't signed in to gh on this host",
        )

        const r = runIn(null, "me")
        assert.include(yield* refusal(gh.run("gh", { args: ["pr", "view", "https://evil.example.com/o/r/pull/1"] }, r)), "not evil.example.com")
        assert.include(yield* refusal(gh.run("gh", { args: ["pr", "view", "-c", "https://evil.example.com/o/r/pull/2"] }, r)), "not evil.example.com")
        yield* gh.run("gh", { args: ["repo", "edit", "o/r", "--homepage", "https://example.com"] }, r)
        eq(
          (yield* fake.calls).filter((c) => c.args.includes("--help")).map((c) => c.args.join(" ")),
          ["pr view --help", "repo edit --help"],
        )

        const access = yield* GitHubAccess
        const dir = yield* tempDir
        const prView = yield* access.pullRequest(dir, "me", "3", "o/r")
        eq(prView, {
          state: "OPEN",
          headRefName: "feature",
          baseRefName: "main",
          headRefOid: "abc123",
          isCrossRepository: false,
          url: "https://github.com/o/r/pull/3",
        })
        eq([(yield* fake.calls).at(-1)?.as, yield* access.pullRequest(dir, "me", "no-such-branch", "o/r")], ["me", null])
        assert.strictEqual((yield* Effect.flip(access.pullRequest(dir, "me", "3", "x/y")))._tag, "GitHubUnavailable")
        assert.include((yield* Effect.flip(access.pullRequest(dir, "nobody", "3", "o/r"))).reason, "isn't signed in")
      }),
    { agentEnv: { ...PLAIN_GIT, GH_TOKEN: "ambient", GITHUB_TOKEN: "ambient" } },
  )

  test("a merge the board hasn't approved never runs gh", { accounts: [OTHER], repos: { "o/r": { pulls: [fakePull({ number: 1, head: "x" })] } } }, (fake) =>
    Effect.gen(function* () {
      const gh = yield* Gh
      const r = runIn(null, null, "Merging is disabled: not approved")
      for (const [tool, a] of [
        ["gh", { args: "pr --repo=o/r merge 1 --merge".split(" ") }],
        ["gh", { args: "pr -R o/r merge 1".split(" ") }],
        ["gh", { args: "pr merge 1 --repo o/r".split(" ") }],
        ["api", { endpoint: "repos/o/r/pulls/1/merge", method: "PUT" }],
        ["gh", { args: "api graphql --method POST --input /x/payload.json".split(" ") }],
        ["gh", { args: "api graphql -F query=@/x/query.graphql".split(" ") }],
        ["pr_merge", { pr: "https://github.com/o/r/pull/1" }],
      ] as const) {
        const out = yield* gh.run(tool, a, r)
        assert.isTrue(out.failed && out.text.includes("not approved"), `${tool}: ${out.text}`)
      }
      eq(yield* fake.calls, [], "gh ran")
      assert.isFalse((yield* gh.run("gh", { args: "pr view 1 --repo o/r".split(" ") }, r)).failed)
      eq([(yield* fake.calls).length, (yield* fake.pull("o/r", 1))?.state], [1, "OPEN"])
    }),
  )

  test(
    "runs gh, reports failures and Done., and merges stacked PRs with merge-async",
    {
      accounts: [OTHER],
      routes: { "release list": { stdout: "" } },
      repos: {
        "o/r": {
          pulls: [
            fakePull({ number: 2, head: "y", checks: [{ name: "ci", state: "PENDING", bucket: "pending" }] }),
            fakePull({ number: 6, head: "a", stack: 4, state: "MERGED", merged_at: "2026-11-09T00:00:00Z" }),
            fakePull({ number: 7, head: "b", stack: 4, mergeAsync: "pending" }),
            fakePull({ number: 8, head: "c", stack: 5 }),
            fakePull({ number: 9, head: "d" }),
          ],
          stacks: { "4": [6, 7], "5": [7, 8] },
        },
      },
    },
    (fake) =>
      Effect.gen(function* () {
        const gh = yield* Gh
        const failed = yield* gh.run("gh", { args: ["no-such-command"] }, runIn(null))
        assert.isTrue(failed.failed && failed.text.includes('unknown command "no-such-command" for "gh"\n\n(gh exited with exit status: 1)'))
        eq(yield* gh.run("gh", { args: ["release", "list"] }, runIn(null)), { text: "Done.", failed: false })
        const checks = yield* gh.run("pr_checks", { pr: "2", repo: "o/r" }, runIn(null))
        assert.isTrue(!checks.failed && checks.text.includes('"bucket": "pending"'), checks.text)
        assert.include(yield* refusal(gh.run("pr_view", {}, runIn("/nonexistent/dir"))), "/nonexistent/dir is not a directory")

        const merge = (a: Readonly<Record<string, unknown>>) =>
          gh.run("pr_merge", a, runIn(null)).pipe(Effect.provideService(MergePoll, { every: "0 millis", for: "1 minute" }))
        let out = yield* merge({ pr: "https://github.com/o/r/pull/8" })
        assert.isTrue(out.failed && out.text.startsWith("#7, below #8 in its stack on GitHub, isn't merged yet"), out.text)
        out = yield* merge({ pr: "https://github.com/o/r/pull/7", auto: true })
        assert.isTrue(out.failed && out.text.includes("doesn't auto-merge those yet"), out.text)
        out = yield* merge({ pr: "https://github.com/o/r/pull/7", method: "squash" })
        assert.isTrue(!out.failed && out.text.startsWith("Merged #7 (in a stack on GitHub, #4"), out.text)
        const p7 = yield* fake.pull("o/r", 7)
        eq([p7?.state, p7?.mergeMethod, (yield* merge({ pr: "https://github.com/o/r/pull/9" })).failed], ["MERGED", "squash", false])
        const merges = (yield* fake.calls).map((c) => c.args.join(" ")).filter((c) => c.includes("merge") && !c.startsWith("pr view"))
        eq(merges, ["api -X PUT repos/o/r/pulls/7/merge-async -f merge_method=squash", "api repos/o/r/pulls/7/merge-async/u7", "pr merge 9 --repo=o/r --merge"])
      }),
  )

  test(
    "shellEnv uses gh-run shim without tokens, and fetches use only the selected account's HTTPS credentials",
    {
      accounts: [
        { host: "ghe.example.com", login: "me", token: "tok" },
        { host: "ghe.example.com", login: "chosen", token: "test-token" },
      ],
    },
    (fake) =>
      Effect.gen(function* () {
        const gh = yield* Gh
        const shim = `${(yield* DataDir).root}/gh-shim`
        const env = yield* gh.shellEnv("ghe.example.com/me")
        assert.isTrue(env["PATH"]?.startsWith(`${shim}:`))
        eq([env["HUNTAWAY_GH_ACCOUNT"], env["HUNTAWAY_GH_BIN"]], ["ghe.example.com/me", fake.bin])
        assert.isTrue(Object.entries(env).every(([k, v]) => !["GH_TOKEN", "GITHUB_TOKEN"].includes(k) && v !== "tok"))
        assert.strictEqual(yield* read(`${shim}/gh`), "#!/bin/sh\nexec '/opt/it'\\''s/huntaway' gh-run \"$@\"\n")
        assert.strictEqual((yield* Effect.flatMap(FileSystem.FileSystem, (fs) => fs.stat(`${shim}/gh`)).pipe(Effect.orDie)).mode & 0o777, 0o755)
        eq(yield* gh.shellEnv(null), {})
        assert.include(yield* refusal(gh.shellEnv("ghe.example.com/missing")), "isn't signed in to gh")

        const [access, dir] = [yield* GitHubAccess, yield* tempDir]
        yield* gitAll(dir, ["init -q", "remote add origin https://alias/o/r.git", "config url.https://ghe.example.com/.insteadOf https://alias/"])
        yield* git(dir, ["config", "credential.helper", "!f() { echo username=wrong; echo password=wrong; }; f"])
        yield* git(dir, ["config", "http.extraHeader", "Authorization: wrong"])
        const remoteUrl = yield* git(dir, ["remote", "get-url", "origin"])
        assert.strictEqual(remoteUrl, "https://ghe.example.com/o/r.git")
        const fEnv = yield* access.fetchEnv(dir, "ghe.example.com/chosen", remoteUrl)
        assert.isTrue(Object.entries(fEnv).some(([k, v]) => k.startsWith("GIT_CONFIG_KEY_") && v === "http.extraheader"))
        const fill = (e: Readonly<Record<string, string | undefined>>) =>
          gitWith(dir, ["credential", "fill"], { ...PLAIN_GIT, GIT_TERMINAL_PROMPT: "0", ...e }, "protocol=https\nhost=ghe.example.com\n\n")
        assert.include(yield* fill(fEnv), "username=x-access-token\npassword=test-token")
        eq(yield* access.fetchEnv(dir, null, remoteUrl), {})
        const missing = yield* access.fetchEnv(dir, "ghe.example.com/missing", remoteUrl)
        assert.isFalse(Object.values(missing).includes("test-token"))
        assert.notInclude(yield* fill(missing), "password=wrong")
        for (const url of ["git@github-work:o/r.git", "/tmp/local.git", "https://elsewhere.example/o/r.git"])
          eq(yield* access.fetchEnv(dir, "ghe.example.com/missing", url), {}, url)
      }),
    { exe: "/opt/it's/huntaway" },
  )

  test("checks every push URL and blocks dangerous repository config and submodules", { accounts: [ME] }, () =>
    Effect.gen(function* () {
      const gh = yield* Gh
      const dir = yield* tempDir
      const { work } = yield* workAndBare(dir)
      yield* gitAll(work, [
        "remote add two git@github.com:o/r.git",
        "config --add remote.two.pushurl git@github.com:o/r.git",
        "config --add remote.two.pushurl https://evil.example.com/o/r.git",
        "remote add rewritten https://ghe.example.com/o/r.git",
        "config url.https://evil.example.com/.pushInsteadOf https://ghe.example.com/",
        "remote add login https://other:other-token@github.com/o/r.git",
        "remote add user https://other@github.com/o/r.git",
      ])
      const push = (remote: string) => refusal(gh.run("git_push", { remote, branch: "main" }, runIn(work, "me")))
      for (const [remote, why] of [
        ["two", "not evil.example.com"],
        ["rewritten", "not evil.example.com"],
        ["login", "has a login in it"],
        ["user", "has a login in it"],
        ["https://github.com/o/r.git", "there's no remote named https://github.com/o/r.git"],
        ["--all", "bad remote or branch"],
      ] as const)
        assert.include(yield* push(remote), why)

      const r = runIn(work)
      const call = (a: ReadonlyArray<string>) => refusal(gh.run("gh", { args: a }, r))
      for (const [k, v] of [
        ["core.alternateRefsCommand", "touch x"],
        ["submodule.sub.update", "!touch x"],
      ] as const) {
        yield* git(work, ["config", k, v])
        assert.include(yield* call(["repo", "sync"]), k.toLowerCase())
        yield* git(work, ["config", "--unset", k])
      }
      assert.include(yield* call(["pr", "checkout", "1", "--recurse-submodules"]), "--recurse-submodules")

      yield* git(work, ["remote", "add", "origin", "ssh://git@127.0.0.1:1/o/r.git"])
      const ran = `${dir}/ran`
      yield* git(work, ["config", "core.sshCommand", `sh -c 'env > ${ran}' --`])
      assert.include(yield* refusal(gh.run("git_push", { branch: "main" }, r)), "core.sshcommand")
      assert.isFalse(yield* exists(ran), "the repository's ssh command ran")
      assert.include(yield* call(["pr", "view", "1"]), "core.sshcommand")
      yield* git(work, ["config", "--unset", "core.sshCommand"])
      for (const [k, v] of [
        ["remote.origin.receivepack", "touch x"],
        ["http.proxy", "http://127.0.0.1:1"],
        ["http.https://github.com/.sslVerify", "false"],
        ["protocol.ext.allow", "always"],
      ] as const) {
        yield* git(work, ["config", k, v])
        assert.include(yield* refusal(gh.run("git_push", { branch: "main" }, r)), k.toLowerCase())
        yield* git(work, ["config", "--unset", k])
      }
    }),
  )

  it.effect("pushes skip hooks, refuse local paths, skip submodules, hide SSH tokens, strip auth headers, and use HTTPS tokens", () =>
    Effect.gen(function* () {
      const dir = yield* tempDir
      const { work, bare } = yield* workAndBare(dir)
      yield* git(work, ["remote", "add", "origin", "ssh://git@example.invalid/o/r.git"])
      const ran = `${dir}/ran`
      for (const hook of ["pre-push", "reference-transaction"]) yield* write(`${work}/.git/hooks/${hook}`, `#!/bin/sh\ntouch '${ran}'\n`, 0o755)
      const env = yield* fakeSsh(dir, bare, `${dir}/log`)
      yield* withGitHub(
        {},
        () =>
          Effect.map(
            Effect.flatMap(Gh, (gh) => gh.run("git_push", { branch: "main", dir: work }, runIn(work))),
            (o) => assert.isFalse(o.failed, o.text),
          ),
        { agentEnv: env },
      )
      assert.isFalse(yield* exists(ran), "a hook ran")
      assert.match(yield* git(bare, ["rev-parse", "main"]), /^[0-9a-f]{40}$/)

      const dir2 = yield* tempDir
      const { work: w2, bare: b2 } = yield* workAndBare(dir2)
      const ran2 = `${dir2}/ran`
      yield* write(`${b2}/hooks/pre-receive`, `#!/bin/sh\nenv > '${ran2}'\n`, 0o755)
      yield* withGitHub({}, () =>
        Effect.gen(function* () {
          for (const url of [b2, `file://${b2}`]) {
            yield* git(w2, ["remote", "remove", "origin"]).pipe(Effect.ignore)
            yield* git(w2, ["remote", "add", "origin", url])
            const out = yield* (yield* Gh).run("git_push", { branch: "main" }, runIn(w2))
            assert.isTrue(out.failed && out.text.includes("not allowed") && !(yield* exists(ran2)), `${url}: ${out.text}`)
          }
        }),
      )

      const dir3 = yield* tempDir
      const { work: w3, bare: b3 } = yield* workAndBare(dir3)
      yield* Effect.flatMap(FileSystem.FileSystem, (fs) => fs.makeDirectory(`${dir3}/sub`)).pipe(Effect.orDie)
      const { work: subSource } = yield* workAndBare(`${dir3}/sub`)
      yield* git(w3, ["-c", "protocol.file.allow=always", "submodule", "add", "-q", subSource, "sub"])
      yield* gitAll(`${w3}/sub`, ["remote set-url origin ssh://git@example.invalid/sub.git", "commit -q --allow-empty -m unpushed"])
      yield* gitAll(w3, ["commit -q -am sub-moved", "remote add origin ssh://git@example.invalid/o/r.git", "config push.recurseSubmodules on-demand"])
      const log3 = `${dir3}/log`
      const out3 = yield* withGitHub({}, () => Effect.flatMap(Gh, (gh) => gh.run("git_push", { branch: "main" }, runIn(w3))), {
        agentEnv: yield* fakeSsh(dir3, b3, log3),
      })
      assert.notInclude(yield* read(log3), "sub.git", `the submodule was pushed: ${out3.text}`)

      const dir4 = yield* tempDir
      const { work: w4 } = yield* workAndBare(dir4)
      yield* git(w4, ["remote", "add", "origin", "ssh://git@github.com/o/r.git"])
      const seen4 = `${dir4}/seen`
      yield* withGitHub(
        { accounts: [ME] },
        () =>
          Effect.map(
            Effect.flatMap(Gh, (gh) => gh.run("git_push", { branch: "main" }, runIn(w4, "me"))),
            (o) => assert.isTrue(o.failed),
          ),
        {
          agentEnv: { ...PLAIN_GIT, GIT_SSH_COMMAND: `sh -c 'env > ${seen4}; exit 1' --` },
        },
      )
      assert.isTrue((yield* exists(seen4)) && !(yield* read(seen4)).includes("HUNTAWAY_GH_GIT_TOKEN"))

      const seen: Array<string> = []
      const port = yield* Effect.acquireRelease(
        Effect.callback<{ readonly port: number; readonly close: () => void }>((resume) => {
          const server = createServer((conn) => {
            let req = ""
            conn.on("data", (b) => {
              req += b.toString("latin1")
              if (!req.includes("\r\n\r\n")) return
              seen.push(...req.split("\r\n").filter((l) => l.toLowerCase().startsWith("authorization:")))
              conn.end('HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm="x"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n')
            })
            conn.on("error", () => undefined)
          })
          server.listen(0, "127.0.0.1", () => {
            const addr = server.address()
            resume(Effect.succeed({ port: typeof addr === "object" && addr !== null ? addr.port : 0, close: () => server.close() }))
          })
        }),
        (s) => Effect.sync(s.close),
      ).pipe(Effect.map((s) => s.port))
      const dir5 = yield* tempDir
      const url = `http://127.0.0.1:${port}/o/r.git`
      yield* git(dir5, ["init", "-q"])
      for (const key of ["http.extraHeader", `http.http://127.0.0.1:${port}/.extraHeader`, `http.${url}.extraHeader`])
        yield* git(dir5, ["config", key, "Authorization: Basic b3RoZXI6b3RoZXItdG9rZW4="])
      const send = (resets: ReadonlyArray<string>) =>
        Effect.gen(function* () {
          seen.length = 0
          yield* gitWith(dir5, [...resets, "-c", "credential.helper=", "ls-remote", url], { ...PLAIN_GIT, GIT_TERMINAL_PROMPT: "0", GIT_ASKPASS: "/bin/false" })
          return [...seen]
        })
      assert.isTrue((yield* send([])).some((h) => h.includes("b3RoZXI6")))
      const resets = dashC(extraHeaderResets(yield* gitWith(dir5, ["config", "--get-regexp", "^http\\..*extraheader$"], PLAIN_GIT)))
      const sent = yield* send(resets)
      assert.isTrue(
        sent.every((h) => !h.includes("b3RoZXI6")),
        `${sent.join(", ")} with ${resets.join(" ")}`,
      )

      const home = yield* tempDir
      const config = dashC(gitCredentialConfig(parseAccount("octocat") ?? assert.fail("no account")))
      const fill = (host: string) =>
        gitWith(
          home,
          ["-c", "credential.helper=!f() { echo username=theirs; echo password=other; }; f", ...config, "credential", "fill"],
          { HOME: home, XDG_CONFIG_HOME: home, GIT_CONFIG_NOSYSTEM: "1", HUNTAWAY_GH_GIT_TOKEN: "tok123" },
          `protocol=https\nhost=${host}\n\n`,
        )
      const ours = yield* fill("github.com")
      assert.isTrue(ours.includes("username=x-access-token\n") && ours.includes("password=tok123\n"), ours)
      assert.include(yield* fill("gitlab.com"), "password=other\n")
    }).pipe(Effect.provide(NodeServices.layer)),
  )
})
