import { assert, it } from "@effect/vitest"
import { Effect, FileSystem, Option } from "effect"
import type { Layer, Scope } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { git, tempDir } from "@huntaway/testing"
import type { TestBoard } from "@huntaway/testing"
import type { NewTask, ProfileId, Project, ProjectId, Task, TaskId, TaskPatch } from "@huntaway/contracts"
import { Actor } from "../../platform/Changes.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { Projects } from "../../projects/Projects.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { Threads } from "../../threads/Threads.ts"
import { Worktrees } from "../Worktrees.ts"

export type BoardEnv = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
type AnyErr = object | string | number | boolean | symbol | bigint | null | undefined | void
export type BoardEff = Effect.Effect<unknown, AnyErr, BoardEnv>
export type BoardFn = () => Generator<BoardEff, void, never>
export const makeTest = (mode: "live" | "effect", provide: (e: BoardEff) => Effect.Effect<unknown, AnyErr>) => (name: string, f: BoardFn, timeout?: number) =>
  (mode === "live" ? it.live : it.effect)(name, () => provide(Effect.gen(f)), timeout)

const fs = FileSystem.FileSystem
const statKind = (path: string, follow: boolean) =>
  Effect.flatMap(fs, (f) =>
    (follow ? f.stat(path) : f.lstat(path)).pipe(
      Effect.map((i) => i.type),
      Effect.orElseSucceed(() => null),
    ),
  )

export const mkdir = (path: string) => Effect.flatMap(fs, (f) => f.makeDirectory(path, { recursive: true })).pipe(Effect.orDie)
export const write = (path: string, text: string | Uint8Array) =>
  Effect.flatMap(fs, (f) =>
    Effect.andThen(
      f.makeDirectory(path.slice(0, path.lastIndexOf("/")), { recursive: true }),
      typeof text === "string" ? f.writeFileString(path, text) : f.writeFile(path, text),
    ),
  ).pipe(Effect.orDie)
export const writeFiles = (root: string, files: Readonly<Record<string, string | Uint8Array>>) =>
  Effect.forEach(Object.entries(files), ([rel, content]) => write(`${root}/${rel}`, content), { concurrency: 1 })
export const read = (path: string) => Effect.flatMap(fs, (f) => f.readFileString(path)).pipe(Effect.orDie)
export const readOrNull = (path: string) => Effect.flatMap(fs, (f) => Effect.map(Effect.option(f.readFileString(path)), Option.getOrNull))
export const exists = (path: string) => Effect.flatMap(fs, (f) => f.exists(path)).pipe(Effect.orDie)
export const there = (path: string) => Effect.map(statKind(path, false), (t) => t !== null)
export const isLink = (path: string) => Effect.map(statKind(path, false), (t) => t === "SymbolicLink")
export const isDir = (path: string) => Effect.map(statKind(path, true), (t) => t === "Directory")
export const readLink = (path: string) => Effect.flatMap(fs, (f) => f.readLink(path)).pipe(Effect.orDie)
export const remove = (path: string) => Effect.flatMap(fs, (f) => f.remove(path, { recursive: true })).pipe(Effect.orDie)
export const symlink = (target: string, path: string) => Effect.flatMap(fs, (f) => f.symlink(target, path)).pipe(Effect.orDie)
export const renamePath = (from: string, to: string) => Effect.flatMap(fs, (f) => f.rename(from, to)).pipe(Effect.orDie)
export const utimes = (path: string, time: Date | number) => Effect.flatMap(fs, (f) => f.utimes(path, time, time)).pipe(Effect.orDie)
export const sh = (command: string, args: ReadonlyArray<string>) =>
  Effect.flatMap(ChildProcessSpawner.ChildProcessSpawner, (s) => s.string(ChildProcess.make(command, args))).pipe(Effect.orDie)
export const eq = (actual: unknown, expected: unknown, msg?: string) => assert.deepStrictEqual(actual, expected, msg)
export const rev = (dir: string, ref = "HEAD") => git(dir, ["rev-parse", ref])
export const gits = (dir: string, ...cmds: ReadonlyArray<string>) => Effect.forEach(cmds, (c) => git(dir, c.split(" ")), { concurrency: 1 })

export const initRepo = (
  dir: string,
  files?: Readonly<Record<string, string | Uint8Array>>,
  opts: { readonly branch?: string; readonly message?: string; readonly commit?: boolean; readonly configUser?: boolean } = {},
) =>
  Effect.gen(function* () {
    yield* mkdir(dir)
    yield* git(dir, ["init", "-q", "-b", opts.branch ?? "master"])
    if (opts.configUser) yield* Effect.andThen(git(dir, ["config", "user.name", "t"]), git(dir, ["config", "user.email", "t@t"]))
    if (files !== undefined) yield* writeFiles(dir, files)
    if (opts.commit !== false) {
      if (files !== undefined && Object.keys(files).length > 0)
        yield* Effect.andThen(git(dir, ["add", "."]), git(dir, ["commit", "-qm", opts.message ?? "init"]))
      else yield* git(dir, ["commit", "-q", "--allow-empty", "-m", opts.message ?? "init"])
    }
    return dir
  })

export const commitAll = (dir: string, message: string, files?: Readonly<Record<string, string | Uint8Array>>) =>
  Effect.gen(function* () {
    if (files !== undefined) yield* writeFiles(dir, files)
    yield* git(dir, ["add", "-A"])
    yield* git(dir, ["commit", "-qm", message])
    return yield* rev(dir)
  })

let fileCounter = 0
export const commitFile = (dir: string, name: string, content?: string) =>
  Effect.gen(function* () {
    fileCounter++
    yield* write(`${dir}/${name}`, content ?? `${name} ${fileCounter}`)
    yield* git(dir, ["add", name])
    yield* git(dir, ["commit", "-qm", name])
    return yield* rev(dir)
  })

export const squashMerge = (dir: string, branch: string, message: string) =>
  Effect.andThen(git(dir, ["merge", "-q", "--squash", branch]), git(dir, ["commit", "-qm", message]))
export const noFfMerge = (dir: string, branch: string, message = "merge") => git(dir, ["merge", "-q", "--no-ff", "-m", message, branch])

export const fifo = Effect.gen(function* () {
  const path = `${yield* tempDir}/fifo`
  yield* sh("mkfifo", [path])
  return { path, release: Effect.flatMap(fs, (f) => f.writeFileString(path, "go\n")).pipe(Effect.orDie) }
})

export const projectOn = (
  repo: string,
  opts: {
    readonly key?: string
    readonly name?: string
    readonly base_branch?: string | null
    readonly use_worktrees?: boolean
    readonly profile_id?: ProfileId
  } = {},
) =>
  Effect.gen(function* () {
    const key = opts.key ?? "X"
    const profile_id = opts.profile_id ?? (yield* (yield* Profiles).create({ name: `p-${key.toLowerCase()}` })).id
    return yield* (yield* Projects).create({
      profile_id,
      name: opts.name ?? key.toLowerCase(),
      key,
      repo_path: repo,
      base_branch: opts.base_branch === undefined ? "master" : opts.base_branch,
      ...(opts.use_worktrees === undefined ? {} : { use_worktrees: opts.use_worktrees }),
    })
  }).pipe(Effect.orDie)

export const updateProject = (id: ProjectId, patch: Parameters<Projects["Service"]["update"]>[1]) =>
  Effect.flatMap(Projects, (ps) => ps.update(id, patch)).pipe(Effect.orDie)
export const makeTask = (project: Project, title = "Do it", more: Partial<NewTask> = {}) =>
  Effect.flatMap(Tasks, (tasks) => tasks.create({ project_id: project.id, title, ...more }, Actor.user)).pipe(Effect.orDie)
export const getTask = (id: TaskId) => Effect.flatMap(Tasks, (tasks) => tasks.get(id)).pipe(Effect.orDie)
export const setUp = (id: TaskId) => Effect.flatMap(Worktrees, (w) => w.setup(id))
export const patchTask = (id: TaskId, patch: TaskPatch) => Effect.flatMap(Tasks, (tasks) => tasks.update(id, patch, Actor.user))
export const setColumns = (id: TaskId, columns: Partial<Task>) =>
  Effect.flatMap(Tasks, (tasks) => tasks.change(id, () => columns, Actor.board)).pipe(Effect.orDie)
export const noticeItems = (id: TaskId) =>
  Effect.map(Effect.flatMap(Threads, (t) => t.stored(id)).pipe(Effect.orDie), (s) =>
    s.entries.flatMap((e) => (e.item.type === "notice" ? [{ level: e.item.level, text: e.item.text, detail: e.item.detail }] : [])),
  )
export const noticeTexts = (id: TaskId) => Effect.map(noticeItems(id), (items) => items.map((e) => e.text))
export const failure = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.map(Effect.flip(effect), (e) => ("reason" in e && typeof e.reason === "string" ? e.reason : e._tag))

export const taskWithWork = (gitignore = "target/\n") =>
  Effect.gen(function* () {
    const repo = yield* initRepo(`${yield* tempDir}/repo`, { ".gitignore": gitignore })
    const project = yield* projectOn(repo)
    const task = yield* setUp((yield* makeTask(project, "Do it")).id)
    const wt = task.worktree_path ?? ""
    yield* commitFile(wt, "a", "a")
    return { repo, project, task: yield* getTask(task.id), wt, branch: task.branch ?? "" }
  })
