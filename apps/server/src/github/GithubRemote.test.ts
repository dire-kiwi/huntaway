import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer } from "effect"
import { git, tempDir, TestPlatform } from "@huntaway/testing"
import { Git } from "../git/Git.ts"
import { GithubRemote, isGithubCom, remoteRepo } from "./GithubRemote.ts"

const RemoteLive = (sshConfig = "/dev/null") =>
  GithubRemote.layer.pipe(Layer.provideMerge(Git.layer), Layer.provideMerge(TestPlatform({ sshConfig })), Layer.provideMerge(NodeServices.layer))
const githubRepo = (url: string) => {
  const r = remoteRepo(url)
  return r !== null && isGithubCom(r[0]) ? r[1] : null
}
const repoOn = Effect.gen(function* () {
  const dir = yield* tempDir
  yield* git(dir, ["init", "-q", "-b", "master"])
  return dir
})

describe("GithubRemote", () => {
  it("reads GitHub remotes", () => {
    const good =
      "git@github.com:o/r.git github.com:o/r https://github.com/o/r https://github.com/o/r.git/ https://x:token@github.com/o/r.git ssh://git@ssh.github.com:443/o/r.git git://GitHub.com/o/r"
    const bad = "git@gitlab.com:o/r.git https://example.com/github.com/o/r /srv/git/o/r.git ./github.com:o/r https://github.com/o https://github.com/o/r/pull/1"
    for (const url of good.split(" ")) assert.strictEqual(githubRepo(url), "o/r", url)
    for (const url of bad.split(" ")) assert.isNull(githubRepo(url), url)
  })

  it.effect("finds the GitHub remote pull requests go to", () =>
    Effect.gen(function* () {
      const [remote, repo] = [yield* GithubRemote, yield* repoOn]
      assert.isNull(yield* remote.github(repo, "master"))
      yield* git(repo, ["remote", "add", "history", "git@github.com:o/history.git"])
      assert.deepStrictEqual(yield* remote.github(repo, "master"), { remote: "history", repo: "o/history" })
      yield* git(repo, ["remote", "add", "origin", "https://github.com/o/r.git"])
      const origin = { remote: "origin", repo: "o/r" }
      assert.deepStrictEqual([yield* remote.github(repo, "master"), yield* remote.github(repo, null)], [origin, origin])
      yield* git(repo, ["config", "branch.master.remote", "history"])
      assert.strictEqual((yield* remote.github(repo, "master"))?.remote, "history")
      yield* git(repo, ["remote", "set-url", "history", "git@gitlab.com:o/history.git"])
      assert.isNull(yield* remote.github(repo, "master"))
      yield* git(repo, ["remote", "set-url", "--push", "history", "git@github.com:o/mirror.git"])
      assert.strictEqual((yield* remote.github(repo, "master"))?.repo, "o/mirror")
      yield* git(repo, ["remote", "set-url", "--push", "origin", "git@gitlab.com:o/r.git"])
      assert.isNull(yield* remote.github(repo, null))
    }).pipe(Effect.provide(RemoteLive())),
  )

  it.effect("an SSH host alias is the host it stands for", () =>
    Effect.gen(function* () {
      const config = `${yield* tempDir}/ssh_config`
      yield* (yield* FileSystem.FileSystem)
        .writeFileString(config, "Host github-work\n  HostName github.com\n  IdentityFile ~/.ssh/work\nHost ghe\n  HostName GHE.acme.com\n")
        .pipe(Effect.orDie)
      const repo = yield* repoOn
      yield* Effect.gen(function* () {
        const remote = yield* GithubRemote
        yield* git(repo, ["remote", "add", "origin", "git@github-work:o/r.git"])
        assert.deepStrictEqual([yield* remote.pushRepo(repo, null), (yield* remote.github(repo, null))?.repo], [["github.com", "o/r"], "o/r"])
        for (const [url, host, isGh] of [
          ["ssh://git@ghe/o/r.git", "ghe.acme.com", false],
          ["https://github-work/o/r.git", "github-work", undefined],
          ["git@gitlab.com:o/r.git", "gitlab.com", undefined],
        ] as const) {
          yield* git(repo, ["remote", "set-url", "origin", url])
          assert.deepStrictEqual(yield* remote.pushRepo(repo, null), [host, "o/r"])
          if (isGh === false) assert.isNull(yield* remote.github(repo, null))
        }
      }).pipe(Effect.provide(RemoteLive(config)))
    }).pipe(Effect.provide(NodeServices.layer)),
  )
})
