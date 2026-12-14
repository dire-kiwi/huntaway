import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import type { GitStatus, TaskId } from "@huntaway/contracts"
import { badPath, badRev, numstatPaths, parseStatus } from "./changes/parse.ts"
import { ChangesTab } from "./ChangesTab.ts"
import { Git } from "./Git.ts"
import * as H from "./tests/helpers.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const live = H.makeTest("live", (e) => e.pipe(Effect.scoped, Effect.provide(TestBoard())))
const out = (dir: string, args: ReadonlyArray<string>) => Effect.flatMap(Git, (g) => g.ok(dir, args)).pipe(Effect.orDie)
const bytes = (dir: string, args: ReadonlyArray<string>) => Effect.map(Effect.flatMap(Git, (g) => g.bytes(dir, args)).pipe(Effect.orDie), (o) => o.stdout)
const fails = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.map(Effect.flip(effect), (e) => ({
    status: e._tag === "ChangesInvalid" ? 400 : e._tag === "ChangesRefused" ? 409 : 0,
    message: "reason" in e && typeof e.reason === "string" ? `${e.reason}: ${"detail" in e ? String(e.detail) : ""}` : e._tag,
  }))

const fileRow = (path: string, orig: string | null, x: string, y: string) => ({ path, orig_path: orig, x, y })
const lines20 = () => Array.from({ length: 20 }, (_, i) => `${i + 1}\n`).join("")
const taskIn = (repo: string, more: { readonly base_branch?: string | null; readonly use_worktrees?: boolean } = {}) =>
  Effect.flatMap(H.projectOn(repo, more), (p) => Effect.map(H.makeTask(p, "Do it"), (t) => t.id))

const taskRepo = Effect.gen(function* () {
  const repo = yield* H.initRepo(`${yield* tempDir}/repo`, { "f.txt": lines20(), "gone.txt": "bye\n" }, { configUser: true })
  const id = yield* taskIn(repo, { base_branch: "master" })
  const wt = (yield* H.setUp(id).pipe(Effect.orDie)).worktree_path ?? ""
  yield* H.commitAll(wt, "branch work", { "b.txt": "b\n" })
  return { id, wt }
})

const status = (id: TaskId) => Effect.flatMap(ChangesTab, (c) => c.status(id)).pipe(Effect.orDie)
const files = (st: GitStatus) => st.files ?? []
const subjects = (id: TaskId) => Effect.map(status(id), (st) => (st.commits ?? []).map((c) => c.subject))
const diff = (id: TaskId, path: string, staged: boolean, untracked: boolean) => Effect.flatMap(ChangesTab, (c) => c.diff(id, path, { staged, untracked }))
const patchOf = (id: TaskId, path: string, staged: boolean, untracked: boolean) =>
  Effect.map(diff(id, path, staged, untracked).pipe(Effect.orDie), (d) => d.patch)

describe("ChangesTab", () => {
  it("reads the porcelain status", () => {
    const text =
      "# branch.oid 0123abcd\0# branch.head ia/x-1\0# branch.upstream origin/ia/x-1\0# branch.ab +2 -1\0" +
      "1 .M N... 100644 100644 100644 aa aa src/a b.rs\0" +
      "2 R. N... 100644 100644 100644 aa aa R100 new name\0old name\0" +
      "u UU N... 100644 100644 100644 100644 aa bb cc both\0? new dir/x\0"
    const st = parseStatus(text)
    assert.deepStrictEqual([st.head, st.branch, st.upstream, st.ahead, st.behind, st.truncated], ["0123abcd", "ia/x-1", "origin/ia/x-1", 2, 1, false])
    assert.deepStrictEqual(st.files, [
      fileRow("src/a b.rs", null, " ", "M"),
      fileRow("new name", "old name", "R", " "),
      fileRow("both", null, "U", "U"),
      fileRow("new dir/x", null, "?", "?"),
    ])
    const st2 = parseStatus("# branch.oid (initial)\0# branch.head (detached)\0")
    assert.deepStrictEqual([st2.head, st2.branch, st2.files.length], [null, null, 0])
    const many = parseStatus(Array.from({ length: 5001 }, (_, i) => `? f${i}\0`).join(""))
    assert.deepStrictEqual([many.files.length, many.truncated], [5000, true])
  })

  it("checks paths and hashes", () => {
    for (const ok of ["a", "a/b c", "./a", ".hidden/x"]) assert.isNull(badPath(ok), ok)
    for (const bad of ["", "/etc/passwd", "../x", "a/../../x"]) assert.isNotNull(badPath(bad), bad)
    assert.isNull(badRev("0123abcdef"))
    for (const bad of ["--hard", "HEAD", "abc", "0123abcz", "a".repeat(65)]) assert.isNotNull(badRev(bad), bad)
  })

  it("reads the paths of a patch, renames' both", () => {
    assert.deepStrictEqual(numstatPaths("1\t0\ta.txt\x000\t0\t\0old\0new\0-\t-\tbin\0"), ["a.txt", "old", "new", "bin"])
  })

  live("stages lines and files and discards them", function* () {
    const { id, wt } = yield* taskRepo
    const c = yield* ChangesTab
    const f = Array.from({ length: 20 }, (_, k) => k + 1)
      .map((i) => (i === 2 ? "two\n" : i === 15 ? "fifteen\n" : `${i}\n`))
      .join("")
    yield* H.writeFiles(wt, { "f.txt": f, "new/u.txt": "u1\nu2\n" })
    yield* H.remove(`${wt}/gone.txt`)

    const st = yield* status(id)
    H.eq(
      files(st).map((x) => `${x.x}${x.y} ${x.path}`),
      [" M f.txt", " D gone.txt", "?? new/u.txt"],
    )
    H.eq([st.base, st.branch], ["master", yield* git(wt, ["branch", "--show-current"])])
    H.eq(
      (st.commits ?? []).map((x) => [x.subject, x.on_branch]),
      [
        ["branch work", true],
        ["init", false],
      ],
    )

    const patch = yield* patchOf(id, "f.txt", false, false)
    assert.strictEqual(patch.split("\n@@ ").length - 1, 2, patch)
    const first = patch.slice(0, patch.lastIndexOf("\n@@ ") + 1)
    yield* c.apply(id, first, { cached: true, reverse: false })
    const staged = yield* patchOf(id, "f.txt", true, false)
    assert.isTrue(staged.includes("+two\n") && !staged.includes("fifteen"), staged)
    yield* c.apply(id, staged, { cached: true, reverse: true })
    assert.strictEqual(yield* patchOf(id, "f.txt", true, false), "")
    const err = yield* fails(c.apply(id, first.replace("-2\n", "-3\n"), { cached: true, reverse: false }))
    assert.strictEqual(err.status, 409, err.message)

    const u = yield* patchOf(id, "new/u.txt", false, true)
    assert.isTrue(u.includes("new file mode") && u.includes("+++ b/new/u.txt") && u.includes("+u2\n"), u)
    assert.strictEqual((yield* fails(diff(id, "../x", false, true))).status, 400)

    yield* c.stage(id, ["gone.txt"])
    assert.strictEqual(files(yield* status(id))[1]?.x, "D")
    yield* c.stage(id, [])
    H.eq(
      files(yield* status(id)).map((x) => `${x.x}${x.y}`),
      ["M ", "D ", "A "],
    )
    yield* c.unstage(id, ["f.txt"])
    assert.strictEqual(files(yield* status(id))[0]?.x, " ")
    yield* c.unstage(id, [])
    assert.strictEqual(yield* patchOf(id, ".", true, false), "")

    yield* H.write(`${wt}/new/v.txt`, "v\n")
    assert.strictEqual((yield* fails(c.discard(id, ["new"], false))).status, 400)
    assert.isTrue(yield* H.exists(`${wt}/new/v.txt`))
    yield* H.remove(`${wt}/new/v.txt`)

    yield* git(wt, ["add", "new/u.txt"])
    yield* H.write(`${wt}/new/u.txt`, "changed\n")
    yield* c.discard(id, ["gone.txt", "new/u.txt"], false)
    assert.deepStrictEqual([yield* H.read(`${wt}/gone.txt`), yield* H.read(`${wt}/new/u.txt`)], ["bye\n", "u1\nu2\n"])
    yield* git(wt, ["add", "f.txt"])
    yield* H.write(`${wt}/untracked.txt`, "x\n")
    yield* c.discard(id, ["f.txt", "new/u.txt", "untracked.txt"], true)
    assert.deepStrictEqual(files(yield* status(id)), [])
    assert.isFalse((yield* H.exists(`${wt}/new/u.txt`)) || (yield* H.exists(`${wt}/untracked.txt`)))
    assert.strictEqual(yield* H.read(`${wt}/f.txt`), lines20())
    assert.strictEqual((yield* fails(c.discard(id, [], false))).status, 400)
  })

  live("commits, stashes and resets", function* () {
    const { id, wt } = yield* taskRepo
    const c = yield* ChangesTab
    const commitWith = (message: string, amend: boolean, reword: boolean) => c.commit(id, message, { amend, reword })
    const writeStageCommit = (text: string, message: string, amend: boolean, reword: boolean) =>
      Effect.andThen(Effect.andThen(H.write(`${wt}/c.txt`, text), c.stage(id, [])), commitWith(message, amend, reword))

    assert.strictEqual((yield* fails(commitWith(" ", false, false))).status, 400)
    yield* writeStageCommit("c\n", "add c\n\nwith a body", false, false)
    assert.deepStrictEqual(yield* subjects(id), ["add c", "branch work", "init"])
    yield* writeStageCommit("cc\n", "", true, false)
    assert.deepStrictEqual([yield* subjects(id), yield* out(wt, ["show", "HEAD:c.txt"])], [["add c", "branch work", "init"], "cc\n"])
    const head = yield* writeStageCommit("ccc\n", "reworded", true, true)
    assert.deepStrictEqual(yield* subjects(id), ["reworded", "branch work", "init"])
    assert.deepStrictEqual([yield* out(wt, ["show", "HEAD:c.txt"]), yield* out(wt, ["show", ":c.txt"]), head], ["cc\n", "ccc\n", yield* H.rev(wt)])

    const shown = yield* c.show(id, head, false)
    assert.deepStrictEqual([shown.message, shown.sha], ["reworded", head])
    assert.include(shown.patch, "+cc\n")
    assert.strictEqual((yield* fails(c.show(id, "HEAD", false))).status, 400)

    yield* H.write(`${wt}/u.txt`, "u\n")
    yield* c.stash(id, { action: "push", message: "wip" })
    let st = yield* status(id)
    assert.deepStrictEqual(files(st), [])
    const sha = st.stashes?.[0]?.sha ?? ""
    assert.isTrue(st.stashes?.[0]?.subject.endsWith(": wip"))
    assert.include((yield* c.show(id, sha, true)).patch, "+u\n")
    const pop = (of: string) => c.stash(id, { action: "pop", message: "", index: 0, sha: of })
    const changed = yield* fails(pop(head))
    assert.strictEqual(changed.status, 409)
    assert.include(changed.message, "changed_meanwhile")
    assert.strictEqual((yield* fails(c.stash(id, { action: "pop" }))).status, 400)
    yield* pop(sha)
    st = yield* status(id)
    assert.deepStrictEqual([files(st).length, st.stashes?.length], [2, 0])

    const work = (yield* status(id)).commits?.[1]?.sha ?? ""
    assert.strictEqual((yield* fails(c.reset(id, "HEAD~1", "soft"))).status, 400)
    yield* c.reset(id, work, "soft")
    assert.deepStrictEqual([yield* subjects(id), yield* out(wt, ["diff", "--cached", "--name-only"])], [["branch work", "init"], "c.txt\n"])
  })

  live("a folder inside a bigger repository is all that is touched", function* () {
    const home = yield* H.initRepo(`${yield* tempDir}/home`, { ".bashrc": "rc\n", "proj/a.txt": "a\n" }, { message: "dotfiles", configUser: true })
    yield* H.commitFile(home, ".bashrc", "rc\nmine\n")
    const id = yield* taskIn(`${home}/proj`, { use_worktrees: false })
    const c = yield* ChangesTab
    yield* H.writeFiles(home, { ".bashrc": "rc\nmine\nmore\n", "proj/a.txt": "a\nb\n" })

    const st = yield* status(id)
    H.eq([st.folder, files(st).map((f) => f.path), (st.commits ?? []).map((x) => x.subject), st.stashes], ["proj/", ["proj/a.txt"], ["dotfiles"], []])
    yield* c.stage(id, [])
    assert.strictEqual(yield* out(home, ["diff", "--cached", "--name-only"]), "proj/a.txt\n")
    const rc = yield* out(home, ["diff", "--", ".bashrc"])
    const renamed = "diff --git a/proj/a.txt b/.profile\nsimilarity index 100%\nrename from proj/a.txt\nrename to .profile\n"
    for (const eff of [
      c.stage(id, [".bashrc"]),
      c.discard(id, [".bashrc"], true),
      c.apply(id, rc, { cached: true, reverse: false }),
      c.apply(id, renamed, { cached: true, reverse: false }),
    ]) {
      assert.strictEqual((yield* fails(eff)).status, 400)
    }
    const [head, first] = [yield* H.rev(home), yield* H.rev(home, "HEAD~")]
    const reset = yield* fails(c.reset(id, first, "hard"))
    assert.strictEqual(reset.status, 409)
    assert.include(reset.message, "whole_repository")
    assert.strictEqual((yield* fails(c.stash(id, { action: "push" }))).status, 409)
    assert.strictEqual((yield* fails(c.commit(id, "", { amend: true, reword: false }))).status, 409)
    yield* git(home, ["add", ".bashrc"])
    const outside = yield* fails(c.commit(id, "a", { amend: false, reword: false }))
    assert.isTrue(outside.status === 409 && outside.message.includes(".bashrc"), outside.message)
    yield* git(home, ["reset", "-q", "--", ".bashrc"])
    yield* c.commit(id, "a", { amend: false, reword: false })
    H.eq(
      [yield* out(home, ["show", "--name-only", "--format=", "HEAD"]), yield* H.rev(home, "HEAD~"), yield* H.read(`${home}/.bashrc`)],
      ["proj/a.txt\n", head, "rc\nmine\nmore\n"],
    )
  })

  live("unstages before the first commit", function* () {
    const repo = yield* H.initRepo(`${yield* tempDir}/repo`, { a: "a\n", b: "b\n" }, { commit: false, configUser: true })
    const id = yield* taskIn(repo, { use_worktrees: false })
    const c = yield* ChangesTab
    yield* c.stage(id, [])
    const st = yield* status(id)
    assert.deepStrictEqual([st.head, st.commits, files(st)[0]?.x], [null, [], "A"])
    yield* c.unstage(id, ["a"])
    assert.strictEqual(yield* out(repo, ["diff", "--cached", "--name-only"]), "b\n")
    yield* c.unstage(id, [])
    assert.strictEqual(yield* out(repo, ["diff", "--cached", "--name-only"]), "")
  })

  live("files not in UTF-8 are staged whole, not by line", function* () {
    const { id, wt } = yield* taskRepo
    const c = yield* ChangesTab
    const f = new Uint8Array([...new TextEncoder().encode(lines20()), 0x63, 0x61, 0x66, 0xe9, 0x0a])
    const latin = new Uint8Array([0x6e, 0x61, 0xef, 0x76, 0x65, 0x0a])
    yield* H.writeFiles(wt, { "f.txt": f, "latin.txt": latin })
    for (const [path, untracked, line] of [
      ["f.txt", false, "+caf\uFFFD\n"],
      ["latin.txt", true, "+na\uFFFDve\n"],
    ] as const) {
      const d = yield* diff(id, path, false, untracked)
      assert.deepStrictEqual([d.patch, d.not_utf8], ["", true], path)
      assert.include(d.preview ?? "", line, path)
    }
    yield* c.stage(id, ["f.txt", "latin.txt"])
    assert.deepStrictEqual([yield* bytes(wt, ["show", ":f.txt"]), yield* bytes(wt, ["show", ":latin.txt"])], [f, latin])
    assert.isTrue((yield* diff(id, "f.txt", true, false)).not_utf8)
    yield* H.write(`${wt}/utf8.txt`, "café\n")
    const d = yield* diff(id, "utf8.txt", false, true)
    assert.isTrue(d.patch.includes("+café\n") && d.not_utf8 === undefined, d.patch)
    yield* H.write(`${wt}/big.txt`, "x".repeat(100).concat("\n").repeat(42_000))
    assert.deepStrictEqual(yield* diff(id, "big.txt", false, true), { patch: "", too_large: true })
  })

  live("says when there is no repository, and refuses to act on one", function* () {
    const dir = `${yield* tempDir}/plain`
    yield* H.write(`${dir}/a`, "a\n")
    const id = yield* taskIn(dir, { use_worktrees: false })
    assert.deepStrictEqual(yield* status(id), { available: false, reason: "not a git repository" })
    assert.strictEqual((yield* fails(Effect.flatMap(ChangesTab, (c) => c.stage(id, [])))).status, 400)
  })
})
