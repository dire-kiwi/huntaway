import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Option, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { ProfileId, ProjectId, RunId, TaskId, Timestamp } from "@huntaway/contracts"
import type { Task } from "@huntaway/contracts"
import { fakeAgent, git, tempDir, TestBoard } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { PLAN_READY } from "../runs/finish.ts"
import { LaunchFacts } from "../runs/LaunchFacts.ts"
import { RunEnds } from "../runs/RunEnds.ts"
import { RunOutput } from "../runs/RunOutput.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { createsCommit, headerPath, withoutFiles } from "./checkpoints/changed.ts"
import { conversation } from "./checkpoints/conversation.ts"
import type { ConvoResult } from "./checkpoints/conversation.ts"
import type { Checkpoint } from "./checkpoints/model.ts"
import { refName, refPrefix } from "./checkpoints/model.ts"
import { CheckpointCap, Checkpoints } from "./Checkpoints.ts"
import * as H from "./tests/helpers.ts"

const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const sh = (dir: string, args: ReadonlyArray<string>) => git(dir, ["-c", "protocol.file.allow=always", ...args])
const files = (dir: string) => sh(dir, ["status", "--porcelain", "--untracked-files=all"])
const loadTask = (id: TaskId) =>
  Effect.flatMap(TaskRepo, (r) => r.get(id)).pipe(
    Effect.filterOrElse(
      (t) => t !== null,
      () => Effect.die(`task ${id} is gone`),
    ),
  )
const setColumns = (id: TaskId, columns: Parameters<TaskRepo["Service"]["write"]>[1]) => Effect.flatMap(TaskRepo, (r) => r.write(id, columns, AT))
const runRow = (id: RunId) =>
  Effect.flatMap(RunRepo, (r) => r.get(id)).pipe(Effect.flatMap(Option.match({ onNone: () => Effect.die(`run ${id} is gone`), onSome: Effect.succeed })))

const taskRepo = (options: { readonly link?: boolean; readonly labels?: ReadonlyArray<string> } = {}) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const repo = yield* H.initRepo(yield* tempDir, {
      "f.txt": Array.from({ length: 20 }, (_, i) => `${i + 1}\n`).join(""),
      "gone.txt": "bye\n",
      ".gitignore": "*.log\n",
    })
    let path = repo
    if (options.link === true) {
      path = `${yield* tempDir}/link`
      yield* H.symlink(repo, path)
    }
    const wt = `${yield* tempDir}/wt`
    yield* sh(path, ["worktree", "add", "-q", "-b", "ia/x-1", wt, "master"])
    const n = yield* sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM tasks`.pipe(Effect.map((rows) => rows[0]?.n ?? 0))
    const [id, project] = [TaskId.make(`t-${n}`), ProjectId.make(`pr-${n}`)]
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at)
      VALUES (${project}, 'p', ${`x${n}`}, ${`X${n}`}, ${path}, ${`${path}/s`}, ${`${path}/w`}, ${AT})`
    yield* sql`INSERT INTO tasks (id, profile_id, project_id, number, title, status, labels, use_worktree, worktree_state, worktree_path, branch, base_branch, last_activity_at, created_at, updated_at)
      VALUES (${id}, ${ProfileId.make("p")}, ${project}, 1, 'Do it', 'in_progress', ${`[${(options.labels ?? []).map((l) => `"${l}"`).join(",")}]`}, 1, 'ready', ${wt}, 'ia/x-1', 'master', ${AT}, ${AT}, ${AT})`
    return { task: id, wt, repo }
  }).pipe(Effect.orDie)

const start = (task: TaskId, text: string) =>
  Effect.gen(function* () {
    const runs = yield* RunRepo
    const id = RunId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    yield* runs.insert({ id, task_id: task, kind: "prompt", created_at: AT })
    yield* runs.setPhase(id, "running")
    const m = yield* (yield* Threads).userMessage(task, text, {}).pipe(Effect.orDie)
    yield* runs.update(id, { write_no: m, agent_at: `at-${m}` })
    return { run: id, message: m }
  })

const turn = <E, R>(task: TaskId, text: string, work: Effect.Effect<unknown, E, R>) =>
  Effect.gen(function* () {
    const checkpoints = yield* Checkpoints
    const { run, message } = yield* start(task, text)
    yield* checkpoints.beforeRun(yield* loadTask(task), yield* runRow(run))
    yield* work
    yield* checkpoints.afterTurn(yield* runRow(run), "done")
    yield* checkpoints.settled(task)
    return message
  })
const turnGen = (task: TaskId, text: string, f: H.BoardFn) => turn(task, text, Effect.gen(f))

const rewind = (task: TaskId, message: number, convo: boolean, branch: boolean) =>
  Effect.flatMap(Checkpoints, (c) => c.rewind(task, message, { conversation: convo, branch }))
const turns = (task: TaskId) =>
  Effect.flatMap(Checkpoints, (c) => c.turns(task)).pipe(
    Effect.orDie,
    Effect.filterOrElse(
      (ts) => ts.available,
      () => Effect.die("no turns"),
    ),
  )
const list = (task: TaskId) => Effect.flatMap(Checkpoints, (c) => c.settled(task))
const test = H.makeTest("effect", (e) => e.pipe(Effect.scoped, Effect.provide(TestBoard())))
const turnDiff = (task: TaskId, t: { readonly before_n: number | null; readonly n: number } | undefined) =>
  Effect.flatMap(Checkpoints, (c) => c.turnDiff(task, t?.before_n ?? -1, t?.n ?? -1)).pipe(Effect.orDie)

describe("Checkpoints", () => {
  test("a checkpoint leaves the index, branch and stashes alone", function* () {
    const [checkpoints, fs] = [yield* Checkpoints, yield* FileSystem.FileSystem]
    const { task, wt } = yield* taskRepo()
    yield* H.write(`${wt}/f.txt`, "stashed\n")
    yield* sh(wt, ["stash", "push", "-q", "-m", "mine"])
    yield* H.write(`${wt}/staged.txt`, "s\n")
    yield* sh(wt, ["add", "staged.txt"])
    yield* H.writeFiles(wt, { "f.txt": "changed\n", "new/untracked.txt": "u\n", "build.log": "ignored\n" })
    const gitDir = yield* sh(wt, ["rev-parse", "--absolute-git-dir"])
    const index = yield* fs.readFile(`${gitDir}/index`).pipe(Effect.orDie)
    const state = Effect.all([H.rev(wt), sh(wt, ["branch", "--show-current"]), sh(wt, ["stash", "list", "--format=%H %gs"]), files(wt)], { concurrency: 1 })
    const before = yield* state
    let { run } = yield* start(task, "go")
    yield* checkpoints.beforeRun(yield* loadTask(task), yield* runRow(run))
    H.eq(
      (yield* list(task)).map((c) => [c.kind, c.head]),
      [["start", before[0]]],
    )
    H.eq([yield* fs.readFile(`${gitDir}/index`).pipe(Effect.orDie), yield* state], [index, before])
    H.eq((yield* sh(wt, ["ls-tree", "-r", "--name-only", refName(task, 0)])).split("\n"), [
      ".gitignore",
      "f.txt",
      "gone.txt",
      "new/untracked.txt",
      "staged.txt",
    ])
    assert.strictEqual(yield* sh(wt, ["show", `${refName(task, 0)}:f.txt`]), "changed")
    assert.isTrue(
      (yield* fs.readDirectory(gitDir).pipe(Effect.orDie)).every((e) => !e.startsWith("huntaway-")),
      "no scratch index left",
    )
    ;({ run } = yield* start(task, "again"))
    yield* checkpoints.beforeRun(yield* loadTask(task), yield* runRow(run))
    assert.strictEqual((yield* list(task)).length, 1)
  })

  test("a file rewritten in the second the index was written is a change (HA-237)", function* () {
    const { task, wt } = yield* taskRepo()
    yield* sh(wt, ["config", "core.trustctime", "false"])
    const second = 1_700_000_000
    yield* H.utimes(`${wt}/f.txt`, second)
    yield* sh(wt, ["update-index", "-q", "--refresh"])
    yield* H.utimes(yield* sh(wt, ["rev-parse", "--path-format=absolute", "--git-path", "index"]), second)
    const before = (yield* H.readOrNull(`${wt}/f.txt`)) ?? ""
    const after = before.replace("1\n", "x\n")
    assert.strictEqual(after.length, before.length)
    yield* turn(task, "go", Effect.andThen(H.write(`${wt}/f.txt`, after), H.utimes(`${wt}/f.txt`, second)))
    const cp = (yield* list(task)).at(-1)
    assert.deepStrictEqual([cp?.kind, cp?.stats?.files, yield* sh(wt, ["show", `${cp?.sha}:f.txt`])], ["turn", 1, after.trim()])
  })

  test("turns show their own changes and a rewind restores the files", function* () {
    const { task, wt } = yield* taskRepo()
    yield* setColumns(task, { session_id: "sess" })
    yield* H.write(`${wt}/build.log`, "ignored\n")
    const m1 = yield* turn(task, "one", Effect.andThen(H.commitAll(wt, "turn one", { "f.txt": "one\n", "a.txt": "a\n" }), H.remove(`${wt}/gone.txt`)))
    const headOne = yield* H.rev(wt)
    const m2 = yield* turnGen(task, "two", function* () {
      yield* H.writeFiles(wt, { "f.txt": "two\n", "dir/u.txt": "untracked\n", "build.log": "ignored, changed\n" })
      yield* sh(wt, ["add", "f.txt"])
      yield* sh(wt, ["commit", "-qm", "turn two"])
      yield* H.write(`${wt}/a.txt`, "a, changed\n")
    })
    let ts = yield* turns(task)
    const [one, two] = ts.turns
    assert.deepStrictEqual([one?.turn, one?.message_id, one?.text, two?.turn, two?.stats?.files], [1, m1, "one", 2, 3])
    H.eq(
      [two?.rewind, one?.rewind],
      [
        { ok: true, conversation: { ok: true, fresh: false } },
        { ok: true, conversation: { ok: true, fresh: true } },
      ],
    )
    const d = yield* turnDiff(task, two)
    assert.isTrue(d.patch.includes("+two") && d.patch.includes("dir/u.txt") && d.patch.includes("a, changed"), d.patch)
    assert.isFalse(d.patch.includes("gone.txt") || d.patch.includes("build.log"), d.patch)

    const r = yield* rewind(task, m2, true, false).pipe(Effect.orDie)
    H.eq(
      [r.written, r.removed, yield* H.readOrNull(`${wt}/f.txt`), yield* H.readOrNull(`${wt}/a.txt`), yield* H.there(`${wt}/dir`)],
      [2, 1, "one\n", "a\n", false],
    )
    H.eq([yield* H.readOrNull(`${wt}/build.log`), yield* H.rev(wt, "HEAD^"), yield* files(wt)], ["ignored, changed\n", headOne, "M f.txt\n D gone.txt"])
    let t: Task = yield* loadTask(task)
    H.eq(t.rewind, { turn: 2, message_id: m2, session: "sess", resume_at: `at-${m1}` })
    H.eq(
      (yield* list(task)).map((c) => [c.kind, c.stale]),
      [
        ["start", 0],
        ["turn", 0],
        ["turn", 2],
        ["rewind", 1],
      ],
    )
    H.eq(
      [yield* sh(wt, ["show", `${r.kept}:a.txt`]), (yield* Effect.flip(rewind(task, m2, false, false)))._tag, r.message],
      ["a, changed", "CheckpointInvalid", { text: "two", auto: false }],
    )
    yield* turn(task, "three", H.write(`${wt}/c.txt`, "c\n"))
    ts = yield* turns(task)
    H.eq([ts.turns[2]?.turn, ts.turns[2]?.stats?.files, ts.turns[2]?.stale, ts.turns[1]?.rewind.ok], [3, 1, false, false])
    yield* rewind(task, m1, true, true).pipe(Effect.orDie)
    assert.notStrictEqual(yield* H.rev(wt), headOne)
    t = yield* loadTask(task)
    H.eq(
      [yield* files(wt), yield* H.readOrNull(`${wt}/gone.txt`), (yield* H.there(`${wt}/c.txt`)) || (yield* H.there(`${wt}/a.txt`)), t.session_id, t.rewind],
      ["", "bye\n", false, null, null],
    )
  })

  test("rewinding waits for the agent and its reviews", function* () {
    const { task, wt } = yield* taskRepo()
    const m = yield* turn(task, "one", H.write(`${wt}/a.txt`, "a\n"))
    yield* setColumns(task, { running: true })
    const e = yield* Effect.flip(rewind(task, m, false, false))
    H.eq([e._tag, e._tag === "RewindRefused" ? e.reason : null, (yield* turns(task)).turns[0]?.rewind.ok], ["RewindRefused", "agent_running", false])
    yield* setColumns(task, { running: false })
    const sql = yield* SqlClient.SqlClient
    yield* sql`INSERT INTO tasks (id, profile_id, kind, parent_id, title, running, last_activity_at, created_at, updated_at)
      VALUES ('review', 'p', 'review', ${task}, 'Review', 1, ${AT}, ${AT}, ${AT})`.pipe(Effect.orDie)
    const r = yield* Effect.flip(rewind(task, m, false, false))
    assert.isTrue(r._tag === "RewindRefused" && r.detail.includes("review"), r.message)
    yield* sql`UPDATE tasks SET running = 0 WHERE id = 'review'`.pipe(Effect.orDie)
    assert.isTrue(yield* H.there(`${wt}/a.txt`))
    yield* rewind(task, m, false, false).pipe(Effect.orDie)
    assert.isFalse(yield* H.there(`${wt}/a.txt`))
  })

  test("files git hides are left alone", function* () {
    const { task, wt } = yield* taskRepo()
    const sub = yield* H.initRepo(yield* tempDir, undefined, { message: "one" })
    yield* sh(wt, ["submodule", "add", "-q", sub, "sub"])
    yield* H.commitAll(wt, "setup", { "local.cfg": "shared\n", "au.txt": "shared\n" })
    yield* H.gits(wt, "update-index --skip-worktree local.cfg", "update-index --assume-unchanged au.txt")
    yield* H.writeFiles(wt, { "local.cfg": "mine\n", "au.txt": "mine\n" })
    const m = yield* turn(
      task,
      "one",
      Effect.andThen(sh(`${wt}/sub`, ["commit", "-q", "--allow-empty", "-m", "two"]), H.writeFiles(wt, { "a.txt": "a\n", "local.cfg": "mine, changed\n" })),
    )
    const subHead = yield* H.rev(`${wt}/sub`)
    const r = yield* rewind(task, m, false, false).pipe(Effect.orDie)
    H.eq([yield* H.there(`${wt}/a.txt`), r.skipped, yield* H.rev(`${wt}/sub`)], [false, ["sub"], subHead])
    H.eq(
      [yield* H.readOrNull(`${wt}/local.cfg`), yield* H.readOrNull(`${wt}/au.txt`), yield* sh(wt, ["ls-files", "-v", "local.cfg", "au.txt"])],
      ["mine, changed\n", "mine\n", "h au.txt\nS local.cfg"],
    )
  })

  test("a rewind never writes over what the checkpoints don't have", function* () {
    const { task, wt } = yield* taskRepo()
    yield* H.writeFiles(wt, { x: "a file\n", "sub/file": "a folder\n", "local.cfg": "old\n" })
    const m = yield* turnGen(task, "one", function* () {
      yield* H.remove(`${wt}/x`)
      yield* H.writeFiles(wt, { "x/a": "a\n", "x/keep.log": "ignored\n" })
      yield* H.initRepo(`${wt}/x/vendor`, { f: "theirs\n" }, { message: "v" })
      yield* H.write(`${wt}/x/vendor/wip`, "uncommitted\n")
      yield* H.remove(`${wt}/sub`)
      yield* H.initRepo(`${wt}/sub`, { mine: "mine\n" }, { message: "s" })
      yield* H.writeFiles(wt, { ".gitignore": "*.log\nlocal.cfg\n", "local.cfg": "new\n" })
    })
    const r = yield* rewind(task, m, false, false).pipe(Effect.orDie)
    H.eq(
      [r.skipped.toSorted(), yield* H.there(`${wt}/x/a`), yield* H.there(`${wt}/x/vendor/.git`)],
      [["local.cfg", "sub", "sub/file", "x", "x/vendor"], false, true],
    )
    H.eq(
      [yield* H.readOrNull(`${wt}/x/keep.log`), yield* H.readOrNull(`${wt}/x/vendor/wip`), yield* H.readOrNull(`${wt}/sub/mine`)],
      ["ignored\n", "uncommitted\n", "mine\n"],
    )
    H.eq([yield* H.readOrNull(`${wt}/sub/file`), yield* H.readOrNull(`${wt}/local.cfg`), yield* H.readOrNull(`${wt}/.gitignore`)], [null, "new\n", "*.log\n"])
  })

  test("a rewind that fails part way leaves the branch alone", function* () {
    const fs = yield* FileSystem.FileSystem
    const { task, wt } = yield* taskRepo()
    const m = yield* turn(task, "one", Effect.andThen(H.commitAll(wt, "a", { "a.txt": "a\n" }), H.write(`${wt}/ro/f.txt`, "f\n")))
    const head = yield* H.rev(wt)
    yield* fs.chmod(`${wt}/ro`, 0o555).pipe(Effect.orDie)
    const e = yield* Effect.flip(rewind(task, m, false, true))
    yield* fs.chmod(`${wt}/ro`, 0o755).pipe(Effect.orDie)
    assert.isTrue(e._tag === "RewindRefused" && e.detail.includes("part way") && e.detail.includes(refPrefix(task)), e.message)
    assert.strictEqual(yield* H.rev(wt), head)
    yield* rewind(task, m, false, true).pipe(Effect.orDie)
    assert.deepStrictEqual([yield* H.rev(wt), yield* files(wt)], [yield* H.rev(wt, "master"), ""])
  })

  test("a rewind goes to before the first turn a message started", function* () {
    const checkpoints = yield* Checkpoints
    const { task, wt } = yield* taskRepo()
    const { run, message } = yield* start(task, "go")
    yield* checkpoints.beforeRun(yield* loadTask(task), yield* runRow(run))
    yield* H.write(`${wt}/a.txt`, "a\n")
    yield* checkpoints.afterTurn(yield* runRow(run), "done")
    yield* (yield* RunRepo).update(run, { write_no: null })
    yield* H.write(`${wt}/b.txt`, "b\n")
    yield* checkpoints.afterTurn(yield* runRow(run), "done")
    H.eq(
      (yield* list(task)).filter((c) => c.kind === "turn").map((c) => [c.turn, c.write_no]),
      [
        [1, message],
        [2, null],
      ],
    )
    yield* rewind(task, message, false, false).pipe(Effect.orDie)
    assert.isFalse((yield* H.there(`${wt}/a.txt`)) || (yield* H.there(`${wt}/b.txt`)))
  })

  test("a rewind never follows a symlink out of the worktree", function* () {
    const { task, wt } = yield* taskRepo()
    const outside = yield* tempDir
    yield* H.write(`${outside}/keep.txt`, "keep\n")
    const m = yield* turn(task, "one", Effect.andThen(H.symlink(outside, `${wt}/out`), H.write(`${wt}/d/x.txt`, "x\n")))
    yield* H.remove(`${wt}/d`)
    yield* H.symlink(outside, `${wt}/d`)
    yield* H.write(`${outside}/x.txt`, "outside\n")
    yield* rewind(task, m, false, false).pipe(Effect.orDie)
    H.eq([yield* H.there(`${wt}/out`), yield* H.readOrNull(`${outside}/keep.txt`), yield* H.readOrNull(`${outside}/x.txt`)], [false, "keep\n", "outside\n"])
  })

  test("files a merge brought in are left out of a turn", function* () {
    const { task, wt, repo } = yield* taskRepo()
    yield* H.commitAll(wt, "mine", { "mine.txt": "mine\n" })
    yield* H.commitAll(repo, "theirs", { "theirs.txt": "theirs\n", "f.txt": "master's\n" })
    yield* turnGen(task, "merge", function* () {
      yield* H.write(`${wt}/f.txt`, "branch's\n")
      yield* sh(wt, ["commit", "-qam", "branch f"])
      yield* Effect.ignore(sh(wt, ["merge", "-q", "master"]))
      assert.isTrue(yield* H.there(`${yield* sh(wt, ["rev-parse", "--absolute-git-dir"])}/MERGE_HEAD`), "a conflict")
      yield* H.write(`${wt}/f.txt`, "resolved\n")
      yield* H.gits(wt, "add f.txt", "commit -q --no-edit")
      yield* H.write(`${wt}/own.txt`, "own\n")
    })
    const one = (yield* turns(task)).turns[0]
    const d = yield* turnDiff(task, one)
    assert.deepStrictEqual([one?.stats?.excluded, d.excluded], [["theirs.txt"], ["theirs.txt"]])
    assert.isTrue(d.patch.includes("+resolved") && d.patch.includes("own.txt") && !d.patch.includes("theirs.txt"), d.patch)
  })

  test("files a rebase went onto are left out of a turn", function* () {
    const { task, wt, repo } = yield* taskRepo()
    yield* H.commitAll(wt, "mine", { "mine.txt": "mine\n" })
    yield* H.commitAll(repo, "more", { "more.txt": "more\n" })
    yield* turn(task, "rebase", Effect.andThen(H.commitAll(wt, "own", { "own.txt": "own\n" }), sh(wt, ["rebase", "-q", "master"])))
    const ts = yield* turns(task)
    assert.deepStrictEqual([ts.turns[0]?.stats?.excluded, ts.turns[0]?.stats?.files], [["more.txt"], 1])
    const master = yield* H.commitAll(repo, "ff", { "ff.txt": "ff\n" })
    yield* turn(task, "ff", sh(wt, ["reset", "-q", "--hard", master]))
    assert.strictEqual((yield* turns(task)).turns[1]?.stats?.files, 2)
  })

  test("checkpoints go with the worktree (forget), in a repository reached through a symlink", function* () {
    const { task, wt, repo } = yield* taskRepo({ link: true })
    yield* turn(task, "one", H.write(`${wt}/a.txt`, "a\n"))
    const refs = Effect.map(sh(repo, ["for-each-ref", "--format=%(refname)", refPrefix(task)]), (out) => out.split("\n").filter((l) => l !== "").length)
    assert.strictEqual(yield* refs, 2)
    yield* (yield* Checkpoints).forget(task, repo)
    assert.deepStrictEqual([yield* refs, (yield* list(task)).length], [0, 0])
  })

  it.effect("the oldest checkpoints go past the cap", () =>
    Effect.gen(function* () {
      const checkpoints = yield* Checkpoints
      const { task, wt } = yield* taskRepo()
      for (let i = 0; i < 8; i++) {
        const { run } = yield* start(task, `go ${i}`)
        yield* H.write(`${wt}/n.txt`, `${i}\n`)
        yield* checkpoints.afterTurn(yield* runRow(run), "done")
      }
      const cps = yield* list(task)
      const refs = (yield* sh(wt, ["for-each-ref", "--format=%(refname)", refPrefix(task)])).split("\n")
      assert.deepStrictEqual([cps.length, cps[0]?.n, refs.length, refs.includes(refName(task, 2))], [5, 3, 5, false])
    }).pipe(Effect.scoped, Effect.provide(TestBoard().pipe(Layer.provide(Layer.succeed(CheckpointCap, 5))))),
  )
})

const cpBase = { sha: "", tree: "", head: null, run_id: null, status: null, stats: null, created_at: AT } as const
const cp = (n: number, turnNo: number | null, session: string, at: string | null, stale: number): Checkpoint => ({
  ...cpBase,
  n,
  kind: turnNo !== null ? "turn" : "start",
  before_n: n - 1,
  turn: turnNo,
  write_no: turnNo !== null ? turnNo * 10 : null,
  session,
  agent_at: at,
  stale,
})
const resume = (at: string, turnNo: number): ConvoResult => ({
  ok: { _tag: "Back", rewind: { turn: turnNo, message_id: turnNo * 10, session: "s", resume_at: at } },
})
const Json = Schema.fromJsonString(Schema.Unknown)

const output = (agent: FakeAgent, lines: ReadonlyArray<unknown>) =>
  Effect.gen(function* () {
    const [handler, fs] = [yield* RunOutput, yield* FileSystem.FileSystem]
    for (const line of lines) {
      yield* agent.write([line])
      const end = Number((yield* fs.stat(`${agent.dir}/out.jsonl`).pipe(Effect.orDie)).size)
      yield* handler.handle(yield* agent.row, yield* Schema.encodeEffect(Json)(line).pipe(Effect.orDie), end)
    }
  })
const result = (subtype: string) => ({ type: "result", subtype, is_error: subtype !== "success", total_cost_usd: 0, num_turns: 1, session_id: "s1" })
const agentRun = (task: TaskId, text: string) =>
  Effect.gen(function* () {
    const agent = yield* fakeAgent({ task })
    const m = yield* (yield* Threads).userMessage(task, text, {}).pipe(Effect.orDie)
    yield* (yield* RunRepo).update(agent.run.id, { write_no: m })
    yield* (yield* Checkpoints).beforeRun(yield* loadTask(task), agent.run)
    return { agent, message: m }
  })
const ended = (agent: FakeAgent, code = 0) =>
  Effect.flatMap(RunEnds, (r) => r.ended({ _tag: "RunExited", run: agent.run.id, task: agent.run.task_id, exit: { code, signal: null }, errorTail: "" }))
const publishPlan = (task: TaskId, runId: RunId, id: string) =>
  Effect.flatMap(
    SqlClient.SqlClient,
    (sql) =>
      sql`INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, created_at) VALUES (${id}, ${runId}, ${task}, 'publish_document', '{}', 'done', '2026-11-12T00:00:01.000Z')`,
  ).pipe(Effect.orDie)
const finishOk = (agent: FakeAgent) => Effect.andThen(output(agent, [result("success")]), ended(agent))

describe("checkpoints through a run", () => {
  test("a turn's end takes one with its message, and a turn a run never ended takes one at the run's end", function* () {
    const { task, wt } = yield* taskRepo()
    const first = yield* agentRun(task, "one")
    yield* H.write(`${wt}/a.txt`, "a\n")
    yield* output(first.agent, [result("success")])
    H.eq(
      (yield* list(task)).map((c) => [c.kind, c.turn, c.write_no, c.status, c.stats?.files ?? null]),
      [
        ["start", null, null, null, null],
        ["turn", 1, first.message, "done", 1],
      ],
    )
    assert.strictEqual((yield* first.agent.row).write_no, null)
    yield* ended(first.agent)
    const second = yield* agentRun(task, "two")
    yield* H.write(`${wt}/b.txt`, "b\n")
    yield* ended(second.agent, 1)
    const last = (yield* list(task)).at(-1)
    assert.deepStrictEqual([last?.kind, last?.write_no, last?.status], ["turn", second.message, "failed"])
  })

  test("a run that only publishes the plan waits for the user; one that does the work goes to review", function* () {
    const sql = yield* SqlClient.SqlClient
    const { task, wt } = yield* taskRepo({ labels: ["plan"] })
    yield* sql`UPDATE projects SET auto_review = 0`.pipe(Effect.orDie)
    let version = 0
    const planRun = <E, R>(work: Effect.Effect<unknown, E, R>, plan = true) =>
      Effect.gen(function* () {
        yield* setColumns(task, { status: "in_progress", running: true, attention_reason: null })
        const { agent } = yield* agentRun(task, "Go on")
        if (plan) yield* publishPlan(task, agent.run.id, `publish-${++version}`)
        yield* work
        yield* finishOk(agent)
        const t = yield* loadTask(task)
        return [t.status, t.attention_reason]
      })
    const breakUp = sql`INSERT INTO tasks (id, profile_id, title, created_by, last_activity_at, created_at, updated_at)
      VALUES ('step-1', 'p', 'Step 1', ${task}, ${AT}, '2026-11-12T00:00:02.000Z', ${AT})`.pipe(Effect.orDie)
    assert.deepStrictEqual(yield* planRun(Effect.void), ["needs_attention", PLAN_READY])
    assert.deepStrictEqual(yield* planRun(Effect.void), ["needs_attention", PLAN_READY])
    assert.deepStrictEqual(yield* planRun(H.write(`${wt}/f.txt`, "2\n")), ["in_review", null])
    assert.deepStrictEqual(yield* planRun(H.commitAll(wt, "work", { "g.txt": "new\n" })), ["in_review", null])
    yield* H.write(`${wt}/f.txt`, "3\n")
    assert.deepStrictEqual(yield* planRun(sh(wt, ["commit", "-qam", "more"])), ["in_review", null])
    assert.deepStrictEqual(yield* planRun(breakUp), ["in_review", null])
    assert.deepStrictEqual(yield* planRun(Effect.void, false), ["in_review", null])
    yield* setColumns(task, { labels: [] })
    assert.deepStrictEqual(yield* planRun(Effect.void), ["in_review", null])
  })

  test("a plan task that works in its own folder has no code to change", function* () {
    const { task } = yield* taskRepo({ labels: ["plan"] })
    yield* setColumns(task, { use_worktree: false, worktree_state: "none", worktree_path: null, work_dir: `documents/${task}` })
    const { agent } = yield* agentRun(task, "Plan it")
    yield* publishPlan(task, agent.run.id, "publish-1")
    yield* finishOk(agent)
    const t = yield* loadTask(task)
    assert.deepStrictEqual([t.status, t.attention_reason], ["needs_attention", PLAN_READY])
  })

  test("the next run takes the conversation back, and is done with the rollback once its agent starts", function* () {
    const { task } = yield* taskRepo()
    const rollback = { turn: 2, message_id: 7, session: "sess", resume_at: "u1" }
    yield* setColumns(task, { session_id: "sess", rewind: rollback })
    const { agent } = yield* agentRun(task, "again")
    const prepared = yield* (yield* LaunchFacts).claude(agent.run, "again")
    assert.deepStrictEqual([prepared.spec.args[prepared.spec.args.indexOf("--resume-session-at") + 1], prepared.rewind], ["u1", rollback])
    yield* (yield* Checkpoints).rewound(task, prepared.rewind ?? null)
    assert.strictEqual((yield* loadTask(task)).rewind, null)
    const items = (yield* (yield* Threads).stored(task).pipe(Effect.orDie)).entries.map((e) => e.item)
    assert.isTrue(items.some((i) => i.type === "notice" && i.text === "The conversation goes on from before turn 2"))
    yield* setColumns(task, { rewind: { ...rollback, session: "other" } })
    const other = yield* (yield* LaunchFacts).claude(agent.run, "again")
    assert.isFalse(other.spec.args.includes("--resume-session-at"))
    yield* (yield* Checkpoints).rewound(task, other.rewind ?? null)
    assert.strictEqual((yield* loadTask(task)).rewind, null)
    yield* setColumns(task, { rewind: rollback })
    assert.strictEqual((yield* (yield* Checkpoints).cancelRewind(task).pipe(Effect.orDie)).rewind, null)
  })
})

describe("conversation", () => {
  it("goes back to the turn before still in it", () => {
    const rows = [cp(0, null, "s", null, 0), cp(1, 1, "s", "u1", 0), cp(2, 2, "s", "u2", 2), cp(3, 3, "s", "u3", 1), cp(4, 4, "s", "u4", 0)]
    const [r0, r1, , r3, r4] = rows
    if (r0 === undefined || r1 === undefined || r3 === undefined || r4 === undefined) return assert.fail("rows")
    const cases: ReadonlyArray<readonly [string | null, Checkpoint, "claude" | "codex" | "acp", number, ConvoResult]> = [
      ["s", r4, "claude", 10, resume("u3", 4)],
      ["s", r3, "claude", 10, resume("u1", 3)],
      ["s", r1, "claude", 10, { ok: { _tag: "Fresh" } }],
      ["s", r4, "codex", 10, { ok: { _tag: "Back", rewind: { turn: 4, message_id: 40, session: "s", before_turn: "u4" } } }],
      ["s", r1, "codex", 10, { ok: { _tag: "Fresh" } }],
      [null, r4, "claude", 10, { ok: { _tag: "Nothing" } }],
      ["s", r4, "acp", 10, { err: "an ACP agent can't take its conversation back to before a turn" }],
      ["s", r1, "acp", 10, { ok: { _tag: "Fresh" } }],
      [null, r4, "acp", 10, { ok: { _tag: "Nothing" } }],
    ]
    for (const [sess, t, kind, max, expected] of cases) assert.deepStrictEqual(conversation(sess, rows, t, kind, max), expected)
    for (const [sess, t, kind, max] of [
      ["other", r4, "claude", 10],
      ["other", r4, "codex", 10],
      ["s", r1, "claude", 5],
    ] as const)
      assert.isTrue("err" in conversation(sess, rows, t, kind, max))
    return undefined
  })
})

describe("diffs", () => {
  it("reads diff headers, leaves files out of a patch, and tells commits made here", () => {
    for (const [line, expected] of [
      ["diff --git a/x y b/x y", "x y"],
      ["diff --git a/a b/c b/a b/c", "a b/c"],
      ['diff --git "a/t\\tab" "b/t\\tab"', "t\tab"],
      ['diff --git "a/\\303\\251" "b/\\303\\251"', "é"],
    ] as const)
      assert.strictEqual(headerPath(line), expected)
    assert.strictEqual(
      withoutFiles("diff --git a/k b/k\n+k\ndiff --git a/x b/x\n+x\ndiff --git a/k2 b/k2\n+k2\n", new Set(["x"])),
      "diff --git a/k b/k\n+k\ndiff --git a/k2 b/k2\n+k2\n",
    )
    const made =
      "commit: x|commit (amend): x|commit (merge): Merge branch 'master'|merge master: Merge made by the 'ort' strategy.|rebase (pick): x|pull --rebase (pick): x|cherry-pick: x"
    const notMade =
      "merge master: Fast-forward|pull: Fast-forward|rebase (finish): returning to refs/heads/x|rebase (start): checkout master|reset: moving to HEAD~1|checkout: moving from a to b"
    for (const s of made.split("|")) assert.isTrue(createsCommit(s), s)
    for (const s of notMade.split("|")) assert.isFalse(createsCommit(s), s)
  })
})
