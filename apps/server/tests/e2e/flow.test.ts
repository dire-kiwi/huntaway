import { assert, describe } from "@effect/vitest"
import { Effect, Fiber, FileSystem } from "effect"
import type { FakeGitHubState } from "@huntaway/testing"
import { ensureShim, FAKE_CLAUDE, FAKE_CODEX, fakeGitHub, fakePull, git, tempDir } from "@huntaway/testing"
import { httpClient, itLive, setupConfig, startServer, waitTask, withSocket } from "./helpers.ts"

const shim = ensureShim()

const repository = Effect.gen(function* () {
  const dir = yield* tempDir
  const [bare, repo] = [`${dir}/origin.git`, `${dir}/repo`]
  yield* git(dir, ["init", "-q", "--bare", "-b", "main", bare])
  yield* git(dir, ["init", "-q", "-b", "main", repo])
  yield* git(repo, ["commit", "-q", "--allow-empty", "-m", "init"])
  yield* git(repo, ["remote", "add", "origin", bare])
  yield* git(repo, ["push", "-q", "origin", "main"])
  yield* git(repo, ["fetch", "-q", "origin"])
  yield* git(repo, ["remote", "set-url", "--push", "origin", "git@github.com:o/r.git"])
  return repo
})

const toDone = (agent: "claude" | "codex") =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const repo = yield* repository
    const github = yield* fakeGitHub({
      accounts: [{ host: "github.com", login: "me", token: "tok-me", active: true }],
      repos: { "o/r": { pulls: [] } },
      defaultRepo: "o/r",
    })
    const { port, token, dataDir } = yield* startServer(["--claude-bin", FAKE_CLAUDE, "--codex-bin", FAKE_CODEX, "--gh-bin", github.bin], {
      HUNTAWAY_FAKE_CLAUDE_MERGE: "pr",
      HUNTAWAY_FAKE_CLAUDE_GH: github.bin,
      FAKE_CODEX_MERGE: "pr",
      FAKE_CODEX_GH: github.bin,
    })
    const http = yield* httpClient(port, token)
    const [claude, codex] = [yield* setupConfig(http, dataDir, "Claude", "claude"), yield* setupConfig(http, dataDir, "Codex", "codex")]
    const profile = yield* http["profiles.create"]({
      profile: { name: "me", claude_config_ids: [claude.id, codex.id], reviewers: [{ claude_config_id: claude.id, model: null, effort: null }] },
    })
    const project = yield* http["projects.create"]({ project: { profile_id: profile.id, name: "Flow", repo_path: repo } })
    const created = yield* http["tasks.create"]({
      task: {
        profile_id: profile.id,
        project_id: project.id,
        title: "Add a thing",
        description: "fake-commit fake-review-fixes-once",
        claude_config_id: agent === "codex" ? codex.id : claude.id,
      },
    })
    const branch = `ia/${created.key.toLowerCase()}-add-a-thing`
    yield* github.update((s: FakeGitHubState): FakeGitHubState => ({
      ...s,
      repos: { "o/r": { pulls: [fakePull({ number: 7, head: branch, title: "Add a thing" })] } },
    }))

    const after = yield* withSocket(port, token, (socket) =>
      Effect.gen(function* () {
        const reviewed = yield* waitTask(
          socket,
          (t) => t.id === created.id && t.status === "in_review" && !t.running && t.review?.state === "passed" && t.summaries.some((s) => s.state === "done"),
        )
        yield* http["tasks.send"]({ id: created.id, text: "" })
        const inReview = yield* Fiber.join(reviewed)
        const merged = yield* waitTask(socket, (t) => t.id === created.id && t.status === "done")
        yield* http["tasks.update"]({ id: created.id, patch: { status: "ready_for_merge" } })
        return { inReview, done: yield* Fiber.join(merged) }
      }),
    ).pipe(Effect.timeout("90 seconds"))

    assert.deepStrictEqual(
      [after.inReview.worktree_state, after.inReview.branch, after.inReview.pr_url, after.inReview.review?.state],
      ["ready", branch, "https://github.com/o/r/pull/7", "passed"],
    )
    const log = yield* git(repo, ["log", "--format=%s", `main..${branch}`])
    assert.isAtLeast(log.split("\n").filter(Boolean).length, 2, `the first run's commit and the fixes' (${log})`)
    assert.include([null, "done"], after.done.resolution, "merged: done, as done")
    assert.isFalse(after.done.merging)
    assert.strictEqual((yield* github.pull("o/r", 7))?.state, "MERGED")
    const runs = yield* fs.readDirectory(`${dataDir}/runs`)
    const codexRuns = yield* Effect.forEach(runs, (r) => fs.exists(`${dataDir}/runs/${r}/codex.json`), { concurrency: 1 })
    assert.strictEqual(codexRuns.some(Boolean), agent === "codex", agent === "codex" ? "a Codex run" : "no Codex run")
    assert.isTrue(
      (yield* github.calls).some((c) => c.args.slice(0, 2).join(" ") === "pr merge"),
      "the agent merged with gh",
    )
  })

describe.skipIf(shim === null)("M4: a task from To do to Done on its own", () => {
  itLive("with Claude as its agent: worktree, agent, pull request, reviewers, a round of fixes, merge", toDone("claude"))
  itLive("with Codex as its agent", toDone("codex"))
})
