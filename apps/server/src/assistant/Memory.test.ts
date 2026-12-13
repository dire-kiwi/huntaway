import { execFileSync } from "node:child_process"
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { assert, layer } from "@effect/vitest"
import { Effect, FileSystem, Layer } from "effect"
import { TaskId } from "@huntaway/contracts"
import { TestPlatform } from "@huntaway/testing"
import { MEMORY_CAP, MEMORY_FILE, USER_FILE } from "../prompts/memory.ts"
import type { MemoryFacts, MemoryFile } from "../prompts/memory.ts"
import { MAX_COMMITTED, MAX_LISTED } from "./memory/text.ts"
import { gitDir, makeWorkspace } from "./memory/workspace.ts"
import { ContextStatsRepo } from "../agents/ContextStatsRepo.ts"
import { Proc } from "../platform/Proc.ts"
import { Memory, memoryChanges } from "./Memory.ts"
import { die, eq, inc, is, json, tag } from "./tests/helpers.ts"

const GIT_OPTS = ["-c", "user.name=x", "-c", "user.email=x@y", "-c", "commit.gpgsign=false", "-c", "maintenance.autoDetach=false", "-c", "gc.autoDetach=false"]
const git = (dir: string, args: ReadonlyArray<string>, own = true) => {
  const env = {
    PATH: process.env["PATH"] ?? "",
    GIT_CONFIG_GLOBAL: "/dev/null",
    GIT_CONFIG_NOSYSTEM: "1",
    ...(own ? { GIT_DIR: gitDir(dir), GIT_WORK_TREE: dir } : {}),
  }
  return execFileSync("git", ["-C", dir, ...GIT_OPTS, ...args], { env, encoding: "utf8", stdio: "pipe" })
}
const log = (dir: string) =>
  git(dir, ["log", "--format=%an%x1f%s"])
    .split("\n")
    .filter(Boolean)
    .map((l) => l.split("\x1f"))
const shown = (text: string, cut = false): MemoryFile => ({ _tag: "Shown", shown: text, cut, total: text.length })
const miss: MemoryFile = { _tag: "Missing" }
const baseFacts = { dir: "/ws", today: "2026-11-15 (Sunday)", memory: miss, yesterdayLog: { rel: "memory/2026-11-14.md", file: miss }, notes: [] }
const facts = (todayLog: MemoryFile, user: MemoryFile = { _tag: "Empty" }): MemoryFacts => ({
  ...baseFacts,
  user,
  todayLog: { rel: "memory/2026-11-15.md", file: todayLog },
})

const memoryLayer = Memory.layer.pipe(Layer.provide(ContextStatsRepo.layer), Layer.provideMerge(TestPlatform()))
const ws = (name = "ws") => {
  const dir = `${mkdtempSync(`${tmpdir()}/huntaway-memory-`)}/${name}`
  mkdirSync(dir, { recursive: true })
  return dir
}
const write = (path: string, text: string) => {
  mkdirSync(path.slice(0, path.lastIndexOf("/")), { recursive: true })
  writeFileSync(path, text)
}
const read = (p: string) => readFileSync(p, "utf8")
const committed = (dir: string) => git(dir, ["ls-files"]).split("\n").filter(Boolean)
const workspace = Effect.gen(function* () {
  return makeWorkspace({ fs: yield* FileSystem.FileSystem, proc: yield* Proc })
})
const commitFile = (dir: string, rel: string, message: string) => Effect.flatMap(workspace, (w) => w.commitFileLocked(dir, "User", rel, message))
const evilScript = () => {
  const [ran, script] = [mkdtempSync(`${tmpdir()}/huntaway-ran-`), `${mkdtempSync(`${tmpdir()}/huntaway-evil-`)}/evil`]
  writeFileSync(script, `#!/bin/sh\ntouch '${ran}'/"$1"\ncat "\${2:-/dev/stdin}"\n`, { mode: 0o755 })
  return { ran, evil: (what: string) => `${script} ${what}` }
}

type Env = Layer.Success<typeof memoryLayer>
type Ctx = { readonly memory: Effect.Success<typeof Memory>; readonly dir: string }

layer(memoryLayer)("Memory", (it) => {
  const test = <A>(name: string, f: (ctx: Ctx) => Generator<Effect.Effect<unknown, Error, Env>, A, never>, seed = true) =>
    it.effect(name, () =>
      Effect.gen(function* () {
        const memory = yield* Memory
        const dir = ws()
        if (seed) yield* memory.ensure(dir)
        return yield* Effect.gen(() => f({ memory, dir }))
      }),
    )
  const raw = <A>(name: string, f: (ctx: Ctx) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) => test(name, f, false)
  raw("seeding leaves what is there", function* ({ memory, dir }) {
    yield* memory.ensure(dir)
    assert.isTrue(read(`${dir}/${USER_FILE}`).startsWith("# About the user") && read(`${dir}/${MEMORY_FILE}`).startsWith("# Memory"))
    assert.isTrue(lstatSync(`${dir}/memory`).isDirectory())
    writeFileSync(`${dir}/${USER_FILE}`, "mine")
    unlinkSync(`${dir}/${MEMORY_FILE}`)
    yield* memory.ensure(dir)
    eq([read(`${dir}/${USER_FILE}`), existsSync(`${dir}/${MEMORY_FILE}`)], ["mine", true])
    const target = `${ws("t")}/made`
    unlinkSync(`${dir}/${MEMORY_FILE}`)
    symlinkSync(target, `${dir}/${MEMORY_FILE}`)
    yield* memory.ensure(dir)
    assert.isFalse(existsSync(target))
    writeFileSync(`${dir}/.gitignore`, "mine\n")
    yield* memory.ensure(dir)
    is(read(`${dir}/.gitignore`), "mine\n")
  })
  test("the workspace is committed only when it changed", function* ({ memory, dir }) {
    assert.isTrue(lstatSync(gitDir(dir)).isDirectory() && !existsSync(`${dir}/.git`))
    eq([gitDir(dir), log(dir)], [`${dir}.git`, [["Assistant", "Start the assistant's memory"]]])
    yield* memory.ensure(dir)
    assert.isNull(yield* memory.commitAll(dir))
    write(`${dir}/${MEMORY_FILE}`, "# Memory\n- a fact\n")
    write(`${dir}/memory/2026-11-04.md`, "- a log\n")
    eq([(yield* memory.commitAll(dir))?.length, log(dir)[0], yield* memory.commitAll(dir)], [40, ["Assistant", "Update MEMORY.md, memory/2026-11-04.md"], null])
    unlinkSync(`${dir}/memory/2026-11-04.md`)
    assert.isNotNull(yield* memory.commitAll(dir))
    write(`${dir}/${USER_FILE}`, "user's edit")
    write(`${dir}/notes.md`, "assistant's note")
    assert.isNotNull(yield* commitFile(dir, USER_FILE, "Edit USER.md"))
    eq([yield* commitFile(dir, USER_FILE, "Edit USER.md"), log(dir)[0], log(dir).length], [null, ["You", "Edit USER.md"], 4])
    assert.isNotNull(yield* memory.commitAll(dir))
    is(log(dir)[0]?.[1], "Update notes.md")
  })
  raw("a workspace in another repository gets its own", function* ({ memory }) {
    const outer = ws("outer")
    git(outer, ["init", "-q"], false)
    const dir = `${outer}/assistants/t1`
    mkdirSync(dir, { recursive: true })
    assert.isNull(yield* memory.commitAll(dir))
    yield* memory.ensure(dir)
    is(log(dir).length, 1)
    assert.throws(() => git(outer, ["rev-parse", "HEAD"], false))
  })
  test("what .gitignore lists and big files aren't committed", function* ({ memory, dir }) {
    eq(committed(dir), [".gitignore", "MEMORY.md", "USER.md"])
    const seed = [
      [".env", "TOKEN=secret"],
      ["downloads/report.pdf", "pdf"],
      ["node_modules/x/index.js", "js"],
      ["big.bin", "x".repeat(MAX_COMMITTED + 1)],
      ["notes.md", "notes"],
      ["brief.html", "<p>brief</p>"],
      ["brief.json", "[]"],
    ] as const
    for (const [rel, body] of seed) write(`${dir}/${rel}`, body)
    assert.isNotNull(yield* memory.commitAll(dir))
    eq(committed(dir), [".gitignore", "MEMORY.md", "USER.md", "notes.md"])
    writeFileSync(Buffer.concat([Buffer.from(`${dir}/bad`), Buffer.from([0xff]), Buffer.from(".md")]), "x")
    write(`${dir}/notes2.md`, "notes")
    assert.isNotNull(yield* memory.commitAll(dir))
    assert.include(committed(dir), "notes2.md")
    write(`${dir}/big2.bin`, "x".repeat(MAX_COMMITTED + 1))
    assert.isNull(yield* memory.commitAll(dir))
    write(`${dir}/notes.md`, "y".repeat(MAX_COMMITTED + 1))
    unlinkSync(`${dir}/${MEMORY_FILE}`)
    assert.isNotNull(yield* memory.commitAll(dir))
    eq(
      [committed(dir), git(dir, ["show", "HEAD:notes.md"]), yield* commitFile(dir, ".env", "Edit .env")],
      [[".gitignore", "USER.md", "notes.md", "notes2.md"], "notes", null],
    )
  })
  raw("git stays in the workspace's own repository", function* ({ memory }) {
    const other = ws("other")
    yield* memory.ensure(other)
    let dir = ws()
    symlinkSync(gitDir(other), gitDir(dir))
    eq([yield* tag(memory.ensure(dir)), yield* memory.commitAll(dir), log(other).length], ["Unavailable", null, 1])
    unlinkSync(gitDir(dir))
    symlinkSync(gitDir(other), `${dir}/.git`)
    yield* memory.ensure(dir)
    eq([log(dir).length, log(other).length], [1, 1])
    dir = ws("ws2")
    yield* memory.ensure(dir)
    writeFileSync(`${other}/theirs.md`, "THEIRS")
    git(dir, ["config", "core.worktree", other])
    write(`${dir}/mine.md`, "mine")
    yield* memory.commitAll(dir)
    is(log(dir)[0]?.[1], "Update mine.md")
    assert.throws(() => git(dir, ["show", "HEAD:theirs.md"]))
    write(`${dir}/*.md`, "star")
    write(`${dir}/${USER_FILE}`, "changed")
    assert.isNotNull(yield* commitFile(dir, "*.md", "Edit *.md"))
    is(git(dir, ["show", "--name-only", "--format=", "HEAD"]).trim(), "*.md")
  })
  test("the board runs no git config the assistant can write", function* ({ memory, dir }) {
    const { ran, evil } = evilScript()
    write(
      `${dir}/.git/config`,
      `[filter "evil"]\n\tclean = ${evil("clean")}\n[diff "evil"]\n\ttextconv = ${evil("textconv")}\n[core]\n\tfsmonitor = ${evil("fsmonitor")}\n`,
    )
    write(`${dir}/.gitattributes`, "* filter=evil diff=evil\n")
    write(`${dir}/${MEMORY_FILE}`, "- a fact\n")
    const sha = (yield* memory.commitAll(dir)) ?? assert.fail("nothing committed")
    is((yield* memory.read(dir, MEMORY_FILE, sha)).content, "- a fact\n")
    inc((yield* memory.diff(dir, sha, null)).diff, "+- a fact")
    yield* memory.history(dir, MEMORY_FILE)
    eq(readdirSync(ran), [])
  })
  test("a repository in the workspace never runs its config as the board", function* ({ memory, dir }) {
    const { ran, evil } = evilScript()
    const clone = `${dir}/clone`
    mkdirSync(clone)
    git(clone, ["init", "-q"], false)
    writeFileSync(`${clone}/a.txt`, "a\n")
    git(clone, ["add", "-A"], false)
    git(clone, ["commit", "-q", "-m", "c1"], false)
    write(`${dir}/notes.md`, "notes")
    assert.isNotNull(yield* memory.commitAll(dir))
    is(log(dir)[0]?.[1], "Update notes.md")
    const gitlinks = () =>
      [...git(dir, ["ls-files", "-s"]).split("\n"), ...git(dir, ["ls-tree", "-r", "HEAD"]).split("\n")].filter((l) => l.startsWith("160000"))
    eq(gitlinks(), [])
    writeFileSync(`${clone}/.git/config`, `${read(`${clone}/.git/config`)}[filter "evil"]\n\tclean = ${evil("clean")}\n`)
    writeFileSync(`${clone}/.gitattributes`, "* filter=evil\n")
    writeFileSync(`${clone}/a.txt`, "b\n")
    writeFileSync(`${clone}/.git/HEAD`, `${"1".padStart(40, "0")}\n`)
    write(`${dir}/${MEMORY_FILE}`, "- a fact\n")
    assert.isNotNull(yield* memory.commitAll(dir))
    eq([yield* commitFile(dir, "clone/a.txt", "Edit clone/a.txt"), readdirSync(ran), gitlinks()], [null, [], []])
  })
  test("the memory API reads, writes and restores files", function* ({ memory, dir }) {
    const seeded = (yield* memory.read(dir, USER_FILE, null)).content
    assert.isTrue(seeded.startsWith("# About the user"))
    assert.isString((yield* memory.write(dir, USER_FILE, "# Me\n- Ivan\n", seeded, false)).commit)
    is(read(`${dir}/${USER_FILE}`), "# Me\n- Ivan\n")
    const stale = yield* die(Effect.flip(memory.write(dir, USER_FILE, "stale", seeded, false)))
    eq([stale._tag, stale._tag === "Conflict" ? stale.reason : null], ["Conflict", "changed_meanwhile"])
    const today = "memory/2026-11-04.md"
    yield* memory.write(dir, today, "- a log\n", null, false)
    eq([yield* tag(memory.write(dir, today, "x", null, false)), (yield* memory.write(dir, today, "- a log\n", null, true)).commit], ["Conflict", null])
    const [commits, all] = [yield* memory.history(dir, USER_FILE), yield* memory.history(dir, null)]
    eq([commits.length, commits[0]?.author, commits[0]?.message, commits[0]?.files, commits[1]?.author], [2, "You", "Edit USER.md", ["USER.md"], "Assistant"])
    eq([all.length, all[2]?.files], [3, [".gitignore", "MEMORY.md", "USER.md"]])
    const [latest, first] = [commits[0]?.sha ?? "", commits[1]?.sha ?? ""]
    inc((yield* memory.diff(dir, latest, USER_FILE)).diff, "+- Ivan")
    is((yield* memory.read(dir, USER_FILE, first)).content, seeded)
    yield* memory.restore(dir, USER_FILE, first)
    is(read(`${dir}/${USER_FILE}`), seeded)
    assert.isTrue((yield* memory.history(dir, USER_FILE))[0]?.message.startsWith("Restore USER.md as it was in "))
    for (const rev of ["--output=/tmp/x", "HEAD", "HEAD~1", "abc", "0000000000"]) {
      const t = yield* tag(memory.diff(dir, rev, null))
      assert.isTrue(t === "Invalid" || t === "NotFound", `${rev}: ${t}`)
    }
    is(yield* tag(memory.restore(dir, "nope.md", first)), "NotFound")
    const o = yield* memory.overview(TaskId.make("t"), dir)
    eq([o.files.map((f) => f.path), o.cap, o.history], [["USER.md", "MEMORY.md", today, ".gitignore"], MEMORY_CAP, true])
  })
  test("paths out of the workspace are refused", function* ({ memory, dir }) {
    const outside = ws("outside")
    writeFileSync(`${outside}/secret`, "SECRET")
    symlinkSync(`${outside}/secret`, `${dir}/link.md`)
    symlinkSync(outside, `${dir}/out`)
    is((yield* memory.read(dir, "./MEMORY.md", null)).path, "./MEMORY.md")
    for (const bad of ["", "../x", "/etc/passwd", "memory/../../x", ".git/config", ".git", "link.md", "out/secret", "out/new.md", "a\\..\\b", "a\0b"]) {
      is(yield* tag(memory.read(dir, bad, null)), "Invalid", json(bad))
      is(yield* tag(memory.write(dir, bad, "x", null, true)), "Invalid", json(bad))
    }
    eq([read(`${outside}/secret`), existsSync(`${outside}/new.md`)], ["SECRET", false])
  })
  test("the list keeps the memory files and latest logs first", function* ({ dir }) {
    for (let i = 0; i < MAX_LISTED + 20; i++) write(`${dir}/aaa/${String(i).padStart(4, "0")}.md`, "x")
    write(`${dir}/memory/2026-11-04.md`, "today")
    write(`${dir}/memory/2026-11-03.md`, "yesterday")
    const files = yield* (yield* workspace).list(dir, "2026-11-04")
    const p = files.map((f) => f.path)
    eq([p.length, files[2]?.chars, files[5]?.chars, files[5]?.size], [MAX_LISTED, 5, null, 1])
    eq(p.slice(0, 6), ["USER.md", "MEMORY.md", "memory/2026-11-04.md", "memory/2026-11-03.md", ".gitignore", "aaa/0000.md"])
  })
  test("restore and overwrite keep an edit not committed yet; saves at once, one wins", function* ({ memory, dir }) {
    const first = git(dir, ["rev-parse", "HEAD"]).trim()
    const shas = Effect.map(memory.history(dir, MEMORY_FILE), (h) => h.map((c) => [c.sha, c.author] as const))
    write(`${dir}/${MEMORY_FILE}`, "- the assistant's edit\n")
    yield* memory.restore(dir, MEMORY_FILE, first)
    let h = yield* shas
    eq([h.map((c) => c[1]), (yield* memory.read(dir, MEMORY_FILE, h[1]?.[0] ?? null)).content], [["You", "Assistant", "Assistant"], "- the assistant's edit\n"])
    write(`${dir}/${MEMORY_FILE}`, "- another edit\n")
    yield* memory.write(dir, MEMORY_FILE, "mine", "stale", true)
    h = yield* shas
    eq([h.length, (yield* memory.read(dir, MEMORY_FILE, h[1]?.[0] ?? null)).content, read(`${dir}/${MEMORY_FILE}`)], [5, "- another edit\n", "mine"])
    const results = yield* Effect.forEach([0, 1, 2, 3], (i) => Effect.result(memory.write(dir, MEMORY_FILE, `save ${i}`, "mine", false)), { concurrency: 4 })
    eq(results.map((r) => r._tag).toSorted(), ["Failure", "Failure", "Failure", "Success"])
  })
  test("a save over a file left out of the history needs what was opened", function* ({ memory, dir }) {
    write(`${dir}/.env`, "TOKEN=the assistant's\n")
    for (const force of [false, true]) {
      const e = yield* die(Effect.flip(memory.write(dir, ".env", "TOKEN=mine\n", "TOKEN=old\n", force)))
      is(e._tag, "Conflict", `force ${force}`)
      if (force) inc(e._tag === "Conflict" ? e.detail : "", "history")
      is(read(`${dir}/.env`), "TOKEN=the assistant's\n")
    }
    eq([(yield* memory.write(dir, ".env", "TOKEN=mine\n", "TOKEN=the assistant's\n", true)).commit, read(`${dir}/.env`)], [null, "TOKEN=mine\n"])
    write(`${dir}/notes.md`, "the assistant's notes\n")
    yield* memory.write(dir, "notes.md", "mine", "old", true)
    is(git(dir, ["show", "HEAD~1:notes.md"]), "the assistant's notes\n")
  })
  test("a file that can't be read is refused, not committed", function* ({ memory, dir }) {
    write(`${dir}/locked.md`, "secret\n")
    chmodSync(`${dir}/locked.md`, 0o000)
    const e = yield* die(Effect.flip(memory.commitAll(dir)))
    chmodSync(`${dir}/locked.md`, 0o644)
    inc(e.reason, "git add failed")
    assert.isNotNull(yield* memory.commitAll(dir))
  })
  it("what changed in a conversation's memory: whole lines added at a file's end, else the file", () => {
    const day = "memory/2026-11-15.md"
    const before = new Map<string, MemoryFile>([
      [USER_FILE, { _tag: "Empty" }],
      [MEMORY_FILE, miss],
      ["memory/2026-11-14.md", miss],
      [day, shown("- one\n")],
    ])
    is(memoryChanges(before, facts(shown("- one\n"))).size, 0)
    eq(memoryChanges(before, facts(shown("- one\n- two\n"))).get(day), { _tag: "Added", added: "- two\n" })
    const partial = new Map([...before, [day, shown("- one")]])
    eq(
      [memoryChanges(partial, facts(shown("- one more\n"))).get(day)?._tag, memoryChanges(before, facts(shown("- one\n- two\n", true))).get(day)?._tag],
      ["Whole", "Whole"],
    )
    eq(memoryChanges(before, facts(miss)).get(day), { _tag: "Whole", file: miss })
    eq(
      [memoryChanges(before, facts(shown("- uno\n- two\n"))).get(day)?._tag, [...memoryChanges(before, facts(shown("- one\n"), shown("# Me\n"))).keys()]],
      ["Whole", [USER_FILE]],
    )
  })
})
