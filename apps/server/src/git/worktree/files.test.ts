import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import { SqlClient } from "effect/sql"
import { git, tempDir, TestBoard } from "@huntaway/testing"
import type { Project, TaskId } from "@huntaway/contracts"
import { checkFileList } from "../../projects/checks.ts"
import { Git } from "../Git.ts"
import * as H from "../tests/helpers.ts"
import { Worktrees } from "../Worktrees.ts"
import { bringIn, checkPattern, INCLUDE_FILE, linkPath, literalMatches, relink } from "./files.ts"

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const live = H.makeTest("live", (e) => e.pipe(Effect.scoped, Effect.provide(TestBoard())))
const notices = (id: TaskId) => Effect.map(H.noticeItems(id), (xs) => xs.map((e) => ({ level: e.level, text: e.text, detail: e.detail ?? "" })))

interface Fixture {
  readonly root: string
  readonly repo: string
  readonly outside: string
  readonly project: Project
}

const fixture = (copyFiles: string, linkFolders: string) =>
  Effect.gen(function* () {
    const root = yield* tempDir
    const [repo, outside] = [`${root}/repo`, `${root}/outside`]
    yield* H.write(`${outside}/passwd`, "outside")
    yield* H.initRepo(
      repo,
      {
        ".gitignore": ".env\nnode_modules/\ncache/\nbuild/\n*.local.json\nleak\nout-dir\nlinked-file\n",
        README: "readme",
        "config/app.local.json": "tracked",
        [INCLUDE_FILE]: "# from the repository\n/config/*.local.json\n",
      },
      { commit: false },
    )
    yield* H.gits(repo, "add .", "add -f config/app.local.json", "commit -qm init")
    yield* H.writeFiles(repo, {
      ".env": "secret",
      "sub/.env": "sub secret",
      "config/dev.local.json": "dev",
      "build/out.txt": "built",
      "node_modules/pkg/index.js": "module",
      "cache/model.bin": "weights",
      "config/app.local.json": "changed",
      "notes.txt": "notes",
    })
    yield* H.symlink(`${outside}/passwd`, `${repo}/leak`)
    yield* H.symlink(outside, `${repo}/out-dir`)
    const project = yield* H.updateProject((yield* H.projectOn(repo)).id, { copy_files: copyFiles, link_folders: linkFolders })
    const fixed: Fixture = { root, repo: project.repo_path, outside, project }
    return fixed
  })

const newTask = (f: Fixture, title: string) =>
  Effect.flatMap(H.makeTask(f.project, title), (t) => Effect.map(H.setUp(t.id), (set) => ({ t: set, wt: set.worktree_path ?? "" })))
const originalsIntact = (f: Fixture) =>
  Effect.gen(function* () {
    H.eq([yield* H.read(`${f.repo}/node_modules/pkg/index.js`), yield* H.read(`${f.repo}/cache/model.bin`)], ["module", "weights"])
    H.eq([yield* H.read(`${f.repo}/.env`), yield* H.read(`${f.outside}/passwd`)], ["secret", "outside"])
  })

const COPY = ".env\n# a comment\nbuild/out.txt\nleak\nnotes.txt\nREADME\nmissing.txt\n../escape\n"
const LINK = "node_modules\n./cache/\nmissing-dir\n.env\nout-dir\nREADME\n/etc\n"

describe("worktree files", () => {
  live("copies ignored files and links ignored folders before the setup script", function* () {
    const f = yield* fixture("", "")
    yield* H.updateProject(f.project.id, { setup_script: "cat .env node_modules/pkg/index.js > seen" })
    yield* (yield* SqlClient.SqlClient)`UPDATE projects SET copy_files = ${COPY}, link_folders = ${LINK} WHERE id = ${f.project.id}`.pipe(Effect.orDie)
    const { t, wt } = yield* newTask(f, "Do it")
    assert.strictEqual(yield* H.read(`${wt}/seen`), "secretmodule")
    yield* H.remove(`${wt}/seen`)
    H.eq([yield* H.read(`${wt}/.env`), yield* H.read(`${wt}/sub/.env`), yield* H.read(`${wt}/build/out.txt`)], ["secret", "sub secret", "built"])
    H.eq([yield* H.read(`${wt}/config/dev.local.json`), yield* H.read(`${wt}/config/app.local.json`)], ["dev", "tracked"])
    for (const not of ["notes.txt", "leak", "out-dir", "missing.txt", "missing-dir"]) assert.isFalse(yield* H.there(`${wt}/${not}`), not)
    H.eq(
      [yield* H.readLink(`${wt}/node_modules`), yield* H.readLink(`${wt}/cache`), yield* H.read(`${wt}/cache/model.bin`)],
      [`${f.repo}/node_modules`, `${f.repo}/cache`, "weights"],
    )
    assert.strictEqual(yield* git(wt, ["status", "--porcelain", "--untracked-files=all"]), "")
    assert.include(yield* H.read(`${f.repo}/.git/info/exclude`), "\n/node_modules\n/cache\n")

    const evs = yield* notices(t.id)
    const e = evs.find((x) => x.text.includes("from the repository"))
    assert.deepStrictEqual([e?.level, e?.text], ["warning", "Copied 4 files and linked 2 folders from the repository (10 left out)"])
    const detail = (e?.detail ?? "").split("\n")
    const expected = `Read .worktreeinclude
copied .env
copied sub/.env
copied config/dev.local.json
linked node_modules -> ${f.repo}/node_modules
left out: leak: a symbolic link
left out: 1 matching file git doesn't ignore (only ignored files are copied): notes.txt
left out: README: tracked by git, not copied
left out: missing.txt: not in the repository
left out: ../escape: patterns are relative to the repository, without ..
left out: missing-dir: not in the repository
left out: .env: not a folder
left out: out-dir: a symbolic link
left out: README: not a folder
left out: /etc: folders are relative to the repository`.split("\n")
    for (const line of expected) assert.include(detail, line)
    const at = (text: string) => evs.findIndex((x) => x.text.startsWith(text))
    assert.isTrue(at("Copied") < at("Running setup script"))
    yield* H.write(`${wt}/node_modules/pkg/new.js`, "new")
    assert.strictEqual(yield* H.read(`${f.repo}/node_modules/pkg/new.js`), "new")
    const second = yield* newTask(f, "Another")
    H.eq([yield* H.isLink(`${second.wt}/node_modules`), (yield* H.read(`${f.repo}/.git/info/exclude`)).split("/node_modules\n").length - 1], [true, 1])
  })

  live("removing a worktree removes its links, not what they lead to", function* () {
    const w = yield* Worktrees
    const f = yield* fixture(".env\n", "node_modules\ncache\n")
    const gone = (wt: string) =>
      Effect.andThen(
        Effect.map(H.exists(wt), (e) => assert.isFalse(e)),
        originalsIntact(f),
      )
    let { t, wt } = yield* newTask(f, "Plain")
    assert.isTrue(yield* H.isLink(`${wt}/node_modules`))
    yield* w.teardown(t.id, { force: false, deleteBranch: false })
    yield* gone(wt)
    ;({ t, wt } = yield* newTask(f, "Forced"))
    yield* H.write(`${wt}/uncommitted`, "u")
    yield* w.teardown(t.id, { force: true, deleteBranch: true })
    yield* gone(wt)
    ;({ t, wt } = yield* newTask(f, "Locked"))
    yield* git(f.repo, ["worktree", "lock", wt])
    yield* w.teardown(t.id, { force: true, deleteBranch: false })
    yield* gone(wt)
    ;({ t, wt } = yield* newTask(f, "Merged"))
    yield* H.commitAll(wt, "a", { a: "a" })
    yield* H.noFfMerge(f.repo, t.branch ?? "")
    yield* H.setColumns(t.id, { status: "done" })
    const [result] = yield* w.removeMerged(f.project.id)
    assert.deepStrictEqual([result?.removed, result?.detail], [true, "merged into master"])
    yield* gone(wt)
    ;({ t, wt } = yield* newTask(f, "Merged too"))
    yield* H.setColumns(t.id, { status: "done" })
    assert.deepStrictEqual(yield* w.removeIfMerged(t.id, false), { _tag: "Removed", into: "master" })
    yield* gone(wt)
    assert.isFalse(yield* H.isLink(`${f.repo}/node_modules`))
  })

  live("never overwrites or writes through a symlink in the worktree", function* () {
    const f = yield* fixture(".env\nbuild/\n", "node_modules\n")
    const { wt } = yield* newTask(f, "Do it")
    yield* H.write(`${wt}/.env`, "mine")
    yield* H.remove(`${wt}/node_modules`)
    yield* H.write(`${wt}/node_modules/own.js`, "own")
    yield* H.remove(`${wt}/build`)
    yield* H.symlink(f.outside, `${wt}/build`)
    const report = yield* bringIn({ git: yield* Git, fs: yield* FileSystem.FileSystem }, f.project, wt)
    H.eq(
      [yield* H.read(`${wt}/.env`), yield* H.isLink(`${wt}/node_modules`), yield* H.exists(`${f.outside}/out.txt`), report.copied, report.linked],
      ["mine", false, false, [], []],
    )
    H.eq(
      [report.existing, report.skipped],
      [[".env", "config/dev.local.json", "sub/.env", "node_modules"], ["build/out.txt: build in the worktree isn't a folder"]],
    )
  })

  live("a task branch that doesn't ignore a file doesn't get it", function* () {
    const f = yield* fixture(".env\n", "")
    yield* git(f.repo, ["checkout", "-q", "-b", "old"])
    yield* H.write(`${f.repo}/.gitignore`, "node_modules/\n")
    yield* H.gits(f.repo, "commit -qam unignore", "checkout -q master")
    const t = yield* H.makeTask(f.project, "Old")
    yield* H.patchTask(t.id, { base_branch: "old" }).pipe(Effect.orDie)
    const wt = (yield* H.setUp(t.id)).worktree_path ?? ""
    assert.deepStrictEqual([yield* H.exists(`${wt}/.env`), yield* git(wt, ["status", "--porcelain"])], [false, ""])
  })

  live("a repository with nothing to bring in logs nothing", function* () {
    const f = yield* fixture("", "")
    yield* H.remove(`${f.repo}/${INCLUDE_FILE}`)
    const { t } = yield* newTask(f, "Do it")
    assert.isFalse((yield* notices(t.id)).some((e) => e.text.includes("from the repository")))
  })

  it.effect("checks what the settings name", () =>
    Effect.gen(function* () {
      assert.deepStrictEqual(linkPath("./models/cache/"), { ok: "models/cache" })
      for (const bad of ["/etc", "~/x", "../x", "a/../../x", ".", ".git", "a/.git/hooks"]) assert.isTrue("err" in linkPath(bad), bad)
      assert.strictEqual(checkPattern("!/config/*.json"), null)
      assert.isTrue(checkPattern("a/../b") !== null && checkPattern("!../b") !== null)
      assert.strictEqual(yield* checkFileList("copy_files", ".env\n# ../comment\n"), ".env\n# ../comment")
      assert.include((yield* Effect.flip(checkFileList("link_folders", "models\n/abs\n"))).reason, "link_folders: /abs")
      assert.strictEqual((yield* Effect.flip(checkFileList("copy_files", "x\n".repeat(201))))._tag, "Invalid")
    }),
  )

  it("matches literal patterns as git would", () => {
    const m = literalMatches
    assert.isTrue(m(".env", ".env") && m(".env", "a/b/.env") && m("build/", "build/x") && m("build", "a/build/x"))
    assert.isTrue(m("/.env", ".env") && !m("/.env", "a/.env") && m("a/b", "a/b/c") && !m("a/b", "x/a/b"))
    assert.isTrue(!m(".env", ".env.local") && !m("build", "builder/x"))
  })

  live("relinks folders after the repository moves", function* () {
    const root = yield* tempDir
    const wt = `${root}/wt`
    yield* H.mkdir(`${wt}/a`)
    yield* H.symlink(`${root}/old/models`, `${wt}/models`)
    yield* H.symlink(`${root}/elsewhere`, `${wt}/a/b`)
    const old = `${root}/old`
    const map = (p: string) => (p === old || p.startsWith(`${old}/`) ? `${root}/new${p.slice(old.length)}` : null)
    yield* relink({ git: yield* Git, fs: yield* FileSystem.FileSystem }, wt, "models\na/b\n", map)
    assert.deepStrictEqual([yield* H.readLink(`${wt}/models`), yield* H.readLink(`${wt}/a/b`)], [`${root}/new/models`, `${root}/elsewhere`])
  })

  live("symlinks in the repository are neither copied nor linked", function* () {
    const f = yield* fixture("alias-file\nvia/x.env\n", "alias-dir\ngit-alias\nvia/inner\n")
    yield* H.writeFiles(f.repo, { "src/app.txt": "tracked app", "src/inner/x.env": "tracked env", "src/x.env": "tracked env" })
    yield* H.gits(f.repo, "add src", "commit -qm src")
    for (const [name, to] of [
      ["alias-file", "src/app.txt"],
      ["alias-dir", "src"],
      ["git-alias", ".git"],
      ["via", "src"],
    ] as const)
      yield* H.symlink(`${f.repo}/${to}`, `${f.repo}/${name}`)
    yield* H.write(`${f.repo}/.git/info/exclude`, "alias-file\nalias-dir\ngit-alias\nvia\n")
    const { t, wt } = yield* newTask(f, "Do it")
    for (const name of ["alias-file", "alias-dir", "git-alias", "via"]) assert.isFalse(yield* H.there(`${wt}/${name}`), name)
    const detail = ((yield* notices(t.id)).find((e) => e.detail.includes("left out"))?.detail ?? "").split("\n")
    for (const line of [
      "left out: alias-file: a symbolic link",
      "left out: alias-dir: a symbolic link",
      "left out: git-alias: a symbolic link",
      "left out: via/inner: via is a symbolic link",
    ])
      assert.include(detail, line)
    assert.strictEqual(yield* H.read(`${f.repo}/src/app.txt`), "tracked app")
  })

  live("a .worktreeinclude that is a symlink isn't read", function* () {
    const f = yield* fixture("", "")
    yield* H.write(`${f.outside}/private`, "CANARY-SECRET\n")
    yield* H.remove(`${f.repo}/${INCLUDE_FILE}`)
    yield* H.symlink(`${f.outside}/private`, `${f.repo}/${INCLUDE_FILE}`)
    const { t, wt } = yield* newTask(f, "Do it")
    const evs = (yield* notices(t.id)).map((e) => `${e.text}\n${e.detail}`).join("\n")
    assert.notInclude(evs, "CANARY")
    assert.include(evs, "left out: .worktreeinclude: a symbolic link, not read")
    assert.isFalse(yield* H.exists(`${wt}/config/dev.local.json`))
  })
})
