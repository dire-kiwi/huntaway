import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import type { TaskId } from "@huntaway/contracts"
import { FilesTab, MAX_FILE, orderHits, parseGrep } from "./FilesTab.ts"
import * as H from "./tests/helpers.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const live = H.makeTest("live", (e) => e.pipe(Effect.scoped, Effect.provide(TestBoard())))
const fails = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.map(Effect.flip(effect), (e) => ("field" in e && "reason" in e ? `${String(e.field)}: ${String(e.reason)}` : e._tag))
const taskIn = (repo: string, more: { readonly use_worktrees?: boolean } = {}) =>
  Effect.flatMap(H.projectOn(repo, more), (p) => Effect.map(H.makeTask(p, "Do it"), (t) => t.id))

const SOURCE = ["import { helper } from './util'", "", "export function parse(text: string) {", "  return helper(text)", "}", ""].join("\n")
const UTIL = ["export const helper = (s: string) => s.trim()", "// helper is used by parse", ""].join("\n")

const taskRepo = Effect.gen(function* () {
  const repo = yield* H.initRepo(
    `${yield* tempDir}/repo`,
    { "src/parse.ts": SOURCE, "src/util.ts": UTIL, "README.md": "# x\n", ".gitignore": "dist/\n" },
    { configUser: true },
  )
  const id = yield* taskIn(repo)
  return { id, wt: (yield* H.setUp(id).pipe(Effect.orDie)).worktree_path ?? "" }
})

const files = (id: TaskId) => Effect.flatMap(FilesTab, (c) => c.files(id)).pipe(Effect.orDie)

describe("FilesTab", () => {
  it("reads git grep's lines, cutting long ones around the name", () => {
    const long = `${"x".repeat(1000)} parse(${"y".repeat(1000)}`
    const hits = parseGrep(`a.ts\x003\x00export function parse() {\nb c.ts\x0010\x00  parse()\nmin.js\x001\x00${long}\nbroken\n`, "parse")
    H.eq(
      hits.map((h) => [h.path, h.line, h.column, h.definition]),
      [
        ["a.ts", 3, 16, true],
        ["b c.ts", 10, 2, false],
        ["min.js", 1, 100, false],
      ],
    )
    assert.deepStrictEqual([hits[2]?.text.slice(100, 105), hits[2]?.text.length], ["parse", 400])
    const order = orderHits(
      [
        { path: "b", line: 1, column: 0, text: "", definition: false },
        { path: "a", line: 1, column: 0, text: "", definition: true },
        { path: "c", line: 2, column: 0, text: "", definition: false },
        { path: "c", line: 1, column: 0, text: "", definition: true },
      ],
      "c",
    )
    H.eq(
      order.map((h) => `${h.path}${h.line}`),
      ["c1", "a1", "c2", "b1"],
    )
  })

  live("lists the working tree's files, untracked ones but not ignored or deleted ones", function* () {
    const { id, wt } = yield* taskRepo
    yield* H.writeFiles(wt, { "src/new.ts": "export const x = 1\n", "dist/out.js": "built\n" })
    yield* H.remove(`${wt}/README.md`)
    H.eq(yield* files(id), { available: true, folder: null, files: [".gitignore", "src/new.ts", "src/parse.ts", "src/util.ts"], truncated: false })
  })

  live("lists what git ignores when asked, an ignored folder's contents once it's opened", function* () {
    const { id, wt } = yield* taskRepo
    const c = yield* FilesTab
    yield* H.writeFiles(wt, {
      ".gitignore": "dist/\n.env\nout\n",
      ".env": "SECRET=1\n",
      "dist/out.js": "built\n",
      "dist/sub/deep.js": "deep\n",
      "dist/.git/config": "not shown\n",
    })
    const outside = yield* tempDir
    yield* H.write(`${outside}/secret.txt`, "secret\n")
    yield* H.symlink(outside, `${wt}/out`)
    const ignored = (open: ReadonlyArray<string>) => c.files(id, { ignored: true, open }).pipe(Effect.orDie)
    const closed = yield* ignored([])
    H.eq(
      [closed.files, closed.ignored],
      [
        [".gitignore", "README.md", "src/parse.ts", "src/util.ts"],
        [".env", "dist/", "out"],
      ],
    )
    assert.deepStrictEqual((yield* ignored(["dist", "src", "out", "../x"])).ignored, [".env", "dist/", "dist/out.js", "dist/sub/", "out"])
    assert.deepStrictEqual((yield* ignored(["dist", "dist/sub"])).ignored, [".env", "dist/", "dist/out.js", "dist/sub/", "dist/sub/deep.js", "out"])
    assert.isUndefined((yield* files(id)).ignored)
  })

  live("reads a file, but nothing outside the working tree, in .git or through a link out", function* () {
    const { id, wt } = yield* taskRepo
    const c = yield* FilesTab
    assert.deepStrictEqual(yield* c.read(id, "src/util.ts").pipe(Effect.orDie), { path: "src/util.ts", size: UTIL.length, text: UTIL })
    yield* H.writeFiles(wt, {
      "bin.dat": new Uint8Array([1, 2, 0, 3]),
      "big.txt": "x".repeat(MAX_FILE + 1),
      "latin1.txt": new Uint8Array([0x63, 0x61, 0x66, 0xe9]),
    })
    assert.deepStrictEqual(yield* c.read(id, "bin.dat").pipe(Effect.orDie), { path: "bin.dat", size: 4, binary: true })
    assert.deepStrictEqual(yield* c.read(id, "big.txt").pipe(Effect.orDie), { path: "big.txt", size: MAX_FILE + 1, too_large: true })
    const latin = yield* c.read(id, "latin1.txt").pipe(Effect.orDie)
    assert.deepStrictEqual([latin.text, latin.not_utf8], ["caf\uFFFD", true])
    const outside = `${yield* tempDir}/secret.txt`
    yield* H.write(outside, "secret\n")
    yield* H.symlink(outside, `${wt}/out.txt`)
    yield* H.symlink("src/util.ts", `${wt}/in.ts`)
    assert.strictEqual((yield* c.read(id, "in.ts").pipe(Effect.orDie)).text, UTIL)
    assert.strictEqual(yield* fails(c.read(id, "out.txt")), "path: out.txt is a link out of the repository")
    yield* git(wt, ["config", "remote.origin.url", "https://token@example.com/x.git"])
    const gitDir = (yield* git(wt, ["rev-parse", "--path-format=absolute", "--git-common-dir"])).trim()
    yield* H.symlink(`${gitDir}/config`, `${wt}/cfg`)
    assert.match(yield* fails(c.read(id, "cfg")), /^path: cfg is a link out of the /)
    for (const bad of ["../x", "/etc/passwd", "", ".git/config", "src/.git/x", ".GIT/config", "src/.Git/x"])
      assert.match(yield* fails(c.read(id, bad)), /^path: not a /, bad)
    assert.deepStrictEqual([yield* fails(c.read(id, "src")), yield* fails(c.read(id, "nope.ts"))], ["path: src isn't a file", "path: no such file: nope.ts"])
  })

  live("finds where a symbol is defined and used, untracked files too", function* () {
    const { id, wt } = yield* taskRepo
    const c = yield* FilesTab
    yield* H.write(`${wt}/src/more.ts`, "helper('x')\nconst helpers = 1\n")
    const found = yield* c.symbol(id, "helper", "src/parse.ts").pipe(Effect.orDie)
    assert.deepStrictEqual(
      found.hits.map((h) => [h.path, h.line, h.column, h.definition]),
      [
        ["src/util.ts", 1, 13, true],
        ["src/parse.ts", 1, 9, false],
        ["src/parse.ts", 4, 9, false],
        ["src/more.ts", 1, 0, false],
        ["src/util.ts", 2, 3, false],
      ],
    )
    assert.isFalse(found.truncated)
    assert.deepStrictEqual((yield* c.symbol(id, "nowhere", undefined).pipe(Effect.orDie)).hits, [])
    yield* H.gits(wt, "config submodule.recurse true", "config grep.column true")
    assert.deepStrictEqual(yield* c.symbol(id, "helper", "src/parse.ts").pipe(Effect.orDie), found)
    yield* H.gits(wt, "config --unset submodule.recurse", "config --unset grep.column")
    for (const bad of ["-e", "a b", "1x", "x".repeat(201)]) assert.match(yield* fails(c.symbol(id, bad, undefined)), /^name: not a symbol's name/, bad)
    yield* H.write(`${wt}/src/opt.ts`, "export const match = 1\nOption.match(x)\n")
    H.eq(
      (yield* c.symbol(id, "match", undefined).pipe(Effect.orDie)).hits.map((h) => [h.line, h.definition]),
      [
        [1, true],
        [2, false],
      ],
    )
  })

  live("in a folder inside a bigger repository, only the folder's files", function* () {
    const home = yield* H.initRepo(
      `${yield* tempDir}/home`,
      { ".bashrc": "helper=1\n", "proj/a.sh": "helper() { :; }\n" },
      { message: "dotfiles", configUser: true },
    )
    const id = yield* taskIn(`${home}/proj`, { use_worktrees: false })
    const c = yield* FilesTab
    assert.deepStrictEqual(yield* files(id), { available: true, folder: "proj/", files: ["proj/a.sh"], truncated: false })
    assert.strictEqual((yield* c.read(id, "proj/a.sh").pipe(Effect.orDie)).text, "helper() { :; }\n")
    assert.strictEqual(yield* fails(c.read(id, ".bashrc")), "path: .bashrc isn't in the project's folder (proj/)")
    yield* H.symlink("../.bashrc", `${home}/proj/rc`)
    yield* H.symlink("../.git", `${home}/proj/g`)
    assert.strictEqual(yield* fails(c.read(id, "proj/rc")), "path: proj/rc is a link out of the project's files")
    assert.strictEqual(yield* fails(c.read(id, "proj/g/config")), "path: proj/g/config is a link out of the project's files")
    H.eq(
      (yield* c.symbol(id, "helper", undefined).pipe(Effect.orDie)).hits.map((h) => h.path),
      ["proj/a.sh"],
    )
  })

  live("leaves out a submodule and an untracked repository of its own, which aren't files", function* () {
    const { id, wt } = yield* taskRepo
    const lib = yield* H.initRepo(`${yield* tempDir}/lib`, { "lib.ts": "export const x = 1\n" }, { message: "lib", configUser: true })
    yield* git(wt, ["-c", "protocol.file.allow=always", "submodule", "add", "-q", lib, "lib"])
    yield* H.initRepo(`${wt}/nested`, { "n.ts": "n\n" }, { commit: false, configUser: true })
    assert.deepStrictEqual((yield* files(id)).files, [".gitignore", ".gitmodules", "README.md", "src/parse.ts", "src/util.ts"])
  })

  live("a folder that isn't a repository", function* () {
    const dir = `${yield* tempDir}/plain`
    yield* H.write(`${dir}/a.txt`, "a\n")
    const id = yield* taskIn(dir, { use_worktrees: false })
    assert.deepStrictEqual(yield* files(id), { available: false, reason: "not a git repository", files: [], truncated: false })
    assert.strictEqual(yield* fails(Effect.flatMap(FilesTab, (c) => c.read(id, "a.txt"))), "repository: not a git repository")
  })
})
