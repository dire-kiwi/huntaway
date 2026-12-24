import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Path } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { ProfileId } from "@huntaway/contracts"
import { tempDir, TestBoard } from "@huntaway/testing"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { Disk, RUNS_KEPT_DAYS } from "./Disk.ts"

const AT = "2026-09-01T00:00:00.000Z"
const eq = <T>(a: T, b: T) => assert.deepStrictEqual(a, b)
const is = <T>(a: T, b: T) => assert.strictEqual(a, b)
type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const test = (name: string, f: () => Generator<Effect.Effect<unknown, object | string, Env>, void, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(TestBoard())))

const write = (p: string, bytes: number) =>
  Effect.gen(function* () {
    const [fs, path] = [yield* FileSystem.FileSystem, yield* Path.Path]
    yield* fs.makeDirectory(path.dirname(p), { recursive: true })
    yield* fs.writeFile(p, new Uint8Array(bytes).fill(120))
  }).pipe(Effect.orDie)

const fakeWorktree = (repo: string, dir: string, bytes: number) =>
  Effect.gen(function* () {
    const [fs, path] = [yield* FileSystem.FileSystem, yield* Path.Path]
    const admin = path.join(repo, ".git/worktrees", path.basename(dir))
    yield* fs.makeDirectory(admin, { recursive: true })
    yield* fs.writeFileString(path.join(admin, "commondir"), "../..\n")
    yield* write(path.join(dir, "file"), bytes)
    yield* fs.writeFileString(path.join(dir, ".git"), `gitdir: ${admin}\n`)
  }).pipe(Effect.orDie)

describe("Disk", () => {
  test("sizes skip nested folders and count hard links once", function* () {
    const [fs, disk, root] = [yield* FileSystem.FileSystem, yield* Disk, `${yield* tempDir}/r`]
    yield* write(`${root}/a`, 10_000)
    yield* write(`${root}/sub/b`, 10_000)
    yield* write(`${root}/skipme/c`, 50_000)
    yield* fs.link(`${root}/a`, `${root}/sub/a-link`)
    const [all, part, missing] = yield* disk.measure([
      { root, skip: [] },
      { root, skip: [`${root}/skipme`] },
      { root: `${root}/missing`, skip: [] },
    ])
    eq([all?.files, part?.files, missing], [3, 2, null])
    eq(yield* disk.measure([]), [])
    assert.isTrue((part?.bytes ?? 0) >= 20_000 && (part?.bytes ?? 0) < (all?.bytes ?? 0))
  })

  test("the worker runs at the priority it has when that is lower than its own", function* () {
    const worker = decodeURIComponent(new URL("../disk-worker.ts", import.meta.url).pathname)
    const r = yield* (yield* Proc).run("nice", ["-n", "11", process.execPath, worker], { stdin: "[]" })
    eq([r.code, r.stdout], [0, "[]"])
  })

  for (const [what, nodeBin] of [
    ["can't start", "/nonexistent/node"],
    ["exits with an error", "false"],
    ["answers nothing", "true"],
  ] as const) {
    it.effect(`a worker that ${what} fails the report with a typed error`, () =>
      Effect.gen(function* () {
        const sql = yield* SqlClient.SqlClient
        yield* sql`INSERT INTO profiles (id, name, created_at) VALUES ('me', 'me', ${AT})`
        is((yield* Effect.flip((yield* Disk).report(ProfileId.make("me"))))._tag, "Unavailable")
      }).pipe(Effect.scoped, Effect.provide(TestBoard({ nodeBin }))),
    )
  }

  test("reports repositories, worktrees and stray folders", function* () {
    const [sql, data, repo] = [yield* SqlClient.SqlClient, yield* DataDir, `${yield* tempDir}/repo`]
    const wts = `${data.projectDir("p1")}/worktrees`
    const files: ReadonlyArray<readonly [string, number]> = [
      [`${repo}/src/main.rs`, 8_000],
      [`${repo}/.git/objects/pack`, 40_000],
      [`${wts}/1-one/big`, 100_000],
      [`${wts}/notes/todo`, 1_000],
      [`${data.projectDir("p1")}/scratch/notes`, 4_000],
      [`${data.runDir("r1")}/out.jsonl`, 30_000],
      [`${data.runDir("r2")}/out.jsonl`, 1_000],
      [`${data.runDir("r2")}/err.log`, 1_000],
      [`${data.runDir("r3")}/out.jsonl`, 5_000],
    ]
    for (const [p, n] of files) yield* write(p, n)
    yield* fakeWorktree(repo, `${wts}/old`, 20_000)
    yield* sql`INSERT INTO profiles (id, name, created_at) VALUES ('me', 'me', ${AT})`
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('p1', 'me', 'Proj', 'PRJ', ${repo}, ${`${data.projectDir("p1")}/scratch`}, ${wts}, ${AT})`
    yield* sql`INSERT INTO tasks (id, profile_id, project_id, kind, number, title, status, worktree_path, last_activity_at, created_at, updated_at) VALUES ('t1', 'me', 'p1', 'task', 1, 'One', 'done', ${`${wts}/1-one`}, ${AT}, ${AT}, ${AT}), ('t2', 'me', 'p1', 'task', 2, 'Gone', 'todo', ${`${wts}/2-gone`}, ${AT}, ${AT}, ${AT}), ('t3', 'me', NULL, 'task', 3, 'Chat', 'todo', NULL, ${AT}, ${AT}, ${AT})`
    yield* sql`INSERT INTO runs (id, task_id, kind, status, created_at) VALUES ('r1', 't1', 'prompt', 'exited', ${AT}), ('r2', 't1', 'prompt', 'exited', ${AT}), ('r3', 't3', 'prompt', 'exited', ${AT}), ('r4', 't2', 'prompt', 'exited', ${AT})`
    const disk = yield* Disk
    const r = yield* disk.report(ProfileId.make("me"))
    const p = r.projects[0]
    eq([r.projects.length, p?.repo?.files, p?.git?.files, p?.other.files, p?.runs.files, r.runs.files, r.runs_kept_days], [1, 3, 2, 1, 3, 1, RUNS_KEPT_DAYS])
    eq(
      p?.worktrees.map((w) => `${w.task_id}:${w.size.files}`),
      ["t1:1", "null:2"],
    )
    assert.isAtLeast(p?.git?.bytes ?? 0, 40_000)
    assert.isAtLeast(p?.worktrees[0]?.size.bytes ?? 0, 100_000)
    assert.isAtLeast(p?.runs.bytes ?? 0, 32_000)
    is((yield* Effect.flip(disk.report(ProfileId.make("nobody"))))._tag, "NotFound")
  })

  test("a shared worktrees folder counts only the repository's worktrees no task has as stray", function* () {
    const [sql, shared] = [yield* SqlClient.SqlClient, `${yield* tempDir}/code`]
    const [a, b] = [`${shared}/a`, `${shared}/b`]
    yield* write(`${a}/.git/HEAD`, 10)
    yield* write(`${b}/.git/HEAD`, 10)
    yield* fakeWorktree(a, `${shared}/a-1`, 1_000)
    yield* fakeWorktree(b, `${shared}/b-1`, 1_000)
    yield* fakeWorktree(a, `${shared}/a-old`, 1_000)
    yield* sql`INSERT INTO profiles (id, name, created_at) VALUES ('me', 'me', ${AT}), ('work', 'work', ${AT})`
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('pa', 'me', 'A', 'A', ${a}, '/nonexistent/a', ${shared}, ${AT}), ('pb', 'work', 'B', 'B', ${b}, '/nonexistent/b', ${shared}, ${AT})`
    yield* sql`INSERT INTO tasks (id, profile_id, project_id, kind, number, title, status, worktree_path, last_activity_at, created_at, updated_at) VALUES ('ta', 'me', 'pa', 'task', 1, 'A one', 'in_progress', ${`${shared}/a-1`}, ${AT}, ${AT}, ${AT}), ('tb', 'work', 'pb', 'task', 1, 'B one', 'in_progress', ${`${shared}/b-1`}, ${AT}, ${AT}, ${AT})`
    const r = yield* (yield* Disk).report(ProfileId.make("me"))
    const wts = (r.projects[0]?.worktrees ?? []).map((w) => `${w.task_id}:${w.path}`).toSorted()
    eq(wts, [`null:${shared}/a-old`, `ta:${shared}/a-1`])
  })
})
