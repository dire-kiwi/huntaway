import { assert, describe, it as test, layer } from "@effect/vitest"
import { Effect } from "effect"
import { git, gitRepo, tempDir, TestBoard } from "@huntaway/testing"
import { Git } from "./Git.ts"
import { lines, pathStartsWith, samePath, stripPathPrefix } from "./paths.ts"
import { eq } from "./tests/helpers.ts"

describe("paths", () => {
  test("compare by whole components", () => {
    for (const [p, pre, ok] of [
      ["/a/b/c", "/a/b", true],
      ["/a/b/", "/a//b", true],
      ["/a/bc", "/a/b", false],
      ["/x", "/", true],
    ] as const)
      assert.strictEqual(pathStartsWith(p, pre), ok)
    for (const [p, pre, out] of [
      ["/a/b/c/d", "/a/b", "c/d"],
      ["/a/b", "/a/b/", ""],
      ["/a/bc", "/a/b", null],
    ] as const)
      assert.strictEqual(stripPathPrefix(p, pre), out)
    assert.isTrue(samePath("/a//b/", "/a/b"))
    eq(lines("a\r\nb\n\nc\n"), ["a", "b", "", "c"])
  })
})

layer(TestBoard())("Git", (it) => {
  it.effect("runs git in a folder, with its failures typed", () =>
    Effect.gen(function* () {
      const [g, repo] = [yield* Git, yield* gitRepo]
      eq([yield* g.isRepo(repo), yield* g.isRepo(yield* tempDir), yield* g.currentBranch(repo)], [true, false, "main"])
      const head = yield* g.commit(repo, "HEAD")
      assert.match(head ?? "", /^[0-9a-f]{40}$/)
      assert.strictEqual(yield* g.commit(repo, "nope"), null)
      yield* git(repo, ["commit", "-q", "--allow-empty", "-m", "two"])
      const two = yield* g.commit(repo, "HEAD")
      eq([yield* g.isAncestor(repo, head ?? "", two ?? ""), yield* g.isAncestor(repo, two ?? "", head ?? "")], [true, false])
      const failed = yield* Effect.flip(g.ok(repo, ["rev-parse", "--verify", "nope"]))
      eq([failed._tag, failed.command, failed.code], ["GitFailed", "git rev-parse --verify nope", 128])
      assert.strictEqual((yield* g.run(repo, ["hash-object", "--stdin"], { stdin: "hello\n" })).stdout.trim(), "ce013625030ba8dba906f756967f9e9ca394464a")
      assert.isFalse((yield* g.run(repo, ["merge-base", "--is-ancestor", "nope", "HEAD"])).ok)
    }),
  )

  it.effect("knows its worktrees and branch names", () =>
    Effect.gen(function* () {
      const [g, repo, other] = [yield* Git, yield* gitRepo, `${yield* tempDir}/wt`]
      yield* git(repo, ["worktree", "add", "-q", "-b", "side", other])
      eq([yield* g.checkedOutIn(repo, "refs/heads/side"), yield* g.checkedOutIn(repo, "refs/heads/nope")], [yield* g.canonicalize(other), null])
      eq([yield* g.isWorktreeOf(repo, other), yield* g.isWorktreeOf(repo, repo), yield* g.isWorktreeOf(repo, yield* tempDir)], [true, true, false])
      eq([yield* g.validBranchName("ia/he-1-thing"), yield* g.validBranchName("a..b"), yield* g.validBranchName("@{-1}")], [true, false, false])
      const out = yield* g.bytes(repo, ["log", "--format=%H"], { maxBytes: 10 })
      eq([out.truncated, out.stdout.length], [true, 10])
    }),
  )
})
