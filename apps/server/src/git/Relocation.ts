import { Context, Deferred, Effect, FileSystem, Layer, Option, Path, Ref } from "effect"
import type { PlatformError } from "effect"
import { Conflict, Invalid } from "@huntaway/contracts"
import type { Project, ProjectId, ProjectPatch, Task } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { isHistory, Projects } from "../projects/Projects.ts"
import type { ProjectNotFound, Relocated } from "../projects/Projects.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Git } from "./Git.ts"
import { expandHome, lines, pathStartsWith, samePath, stripPathPrefix } from "./paths.ts"
import { RelocationRepo } from "./RelocationRepo.ts"
import { relink } from "./worktree/files.ts"
import { folderName } from "./worktree/folder.ts"

export const claudeProjectDir = (cwd: string): string => cwd.replace(/[^A-Za-z0-9]/gu, "-")

const mapping =
  (from: ReadonlyArray<string>, to: string) =>
  (p: string): string | null => {
    for (const f of from) {
      const rest = stripPathPrefix(p, f)
      if (rest !== null) return rest === "" ? to : `${to}/${rest}`
    }
    return null
  }
type Mapping = ReturnType<typeof mapping>

const repoPath = (reason: string) => new Invalid({ field: "repo_path", reason })

const bump = (m: ReadonlyMap<ProjectId, number>, project: ProjectId, by: number) => {
  const out = new Map(m)
  const n = (out.get(project) ?? 0) + by
  if (n <= 0) out.delete(project)
  else out.set(project, n)
  return out
}

interface Moves {
  readonly moving: ReadonlyMap<ProjectId, Deferred.Deferred<void>>
  readonly holds: ReadonlyMap<ProjectId, number>
}

export class Relocation extends Context.Service<Relocation>()("huntaway-server/git/Relocation", {
  make: Effect.gen(function* () {
    const g = yield* Git
    const projects = yield* Projects
    const projectRepo = yield* ProjectRepo
    const tasks = yield* Tasks
    const taskRepo = yield* TaskRepo
    const configs = yield* AgentConfigRepo
    const rows = yield* RelocationRepo
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const state = yield* Ref.make<Moves>({ moving: new Map(), holds: new Map() })

    const home = (p: string) => expandHome(p, config.home)
    const exists = (p: string) => fs.exists(p).pipe(Effect.orElseSucceed(() => false))
    const kind = (p: string) =>
      fs.stat(p).pipe(
        Effect.map((i) => i.type),
        Effect.orElseSucceed(() => null),
      )
    const isDir = (p: string) => Effect.map(kind(p), (k) => k === "Directory")
    const isFile = (p: string) => Effect.map(kind(p), (k) => k === "File")
    const isGitRoot = (p: string) => exists(`${p}/.git`)
    const realPath = (p: string) => fs.realPath(p).pipe(Effect.orElseSucceed(() => null))
    const canonical = (p: string) => Effect.map(realPath(p), (r) => r ?? p)
    const readText = (p: string) => fs.readFileString(p).pipe(Effect.orElseSucceed(() => null))
    const readDir = (dir: string) =>
      fs.readDirectory(dir).pipe(
        Effect.orElseSucceed((): ReadonlyArray<string> => []),
        Effect.map((names) => names.toSorted((a, b) => (a < b ? -1 : a > b ? 1 : 0)).map((n) => path.join(dir, n))),
      )
    const gitQuiet = (dir: string, args: ReadonlyArray<string>) => g.run(dir, args).pipe(Effect.orElseSucceed(() => null))
    const normalize = (p: string) => {
      const n = path.normalize(p)
      return n.length > 1 && n.endsWith("/") ? n.slice(0, -1) : n
    }

    const settled = (project: ProjectId) =>
      Effect.flatMap(Ref.get(state), (s) => {
        const d = s.moving.get(project)
        return d === undefined ? Effect.void : Deferred.await(d)
      })

    const takeHold = (project: ProjectId): Effect.Effect<void> =>
      Effect.flatMap(
        Ref.modify(state, (s): readonly [Deferred.Deferred<void> | null, Moves] => {
          const d = s.moving.get(project)
          return d !== undefined ? [d, s] : [null, { ...s, holds: bump(s.holds, project, 1) }]
        }),
        (d) => (d === null ? Effect.void : Effect.andThen(Deferred.await(d), takeHold(project))),
      )

    const hold =
      (project: ProjectId) =>
      <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
        Effect.uninterruptibleMask((restore) =>
          Effect.andThen(
            restore(takeHold(project)),
            restore(effect).pipe(Effect.ensuring(Ref.update(state, (s) => ({ ...s, holds: bump(s.holds, project, -1) })))),
          ),
        )

    const moving =
      (project: ProjectId) =>
      <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E | Conflict, R> =>
        Effect.uninterruptibleMask((restore) =>
          Effect.gen(function* () {
            const done = yield* Deferred.make<void>()
            const take: Effect.Effect<void, Conflict> = Effect.flatMap(
              Ref.modify(state, (s): readonly [Deferred.Deferred<void> | "held" | null, Moves] => {
                if ((s.holds.get(project) ?? 0) > 0) return ["held", s]
                const d = s.moving.get(project)
                return d !== undefined ? [d, s] : [null, { ...s, moving: new Map(s.moving).set(project, done) }]
              }),
              (d) =>
                d === "held"
                  ? Effect.fail(
                      new Conflict({ reason: "in_use", detail: "one of the project's task worktrees is being set up; move its folder once that's done" }),
                    )
                  : d === null
                    ? Effect.void
                    : Effect.andThen(Deferred.await(d), take),
            )
            yield* restore(take)
            return yield* restore(effect).pipe(
              Effect.ensuring(
                Effect.andThen(
                  Ref.update(state, (s) => {
                    const m = new Map(s.moving)
                    m.delete(project)
                    return { ...s, moving: m }
                  }),
                  Deferred.succeed(done, undefined),
                ),
              ),
            )
          }),
        )

    const oldFolders = (old: string) =>
      Effect.map(realPath(old), (real): ReadonlyArray<string> => (real !== null && !samePath(real, old) ? [old, real] : [old]))

    const worktreeList = Effect.fn("Relocation.worktreeList")(function* (repo: string) {
      const o = yield* gitQuiet(repo, ["worktree", "list", "--porcelain"])
      if (o === null) return new Set<string>()
      const out = new Set<string>()
      for (const l of lines(o.stdout)) if (l.startsWith("worktree ")) out.add(yield* canonical(l.slice("worktree ".length)))
      return out
    })

    const checkMove = Effect.fnUntraced(function* (project: Project, to: string, threads: ReadonlyArray<Task>) {
      const old = project.repo_path
      const others = (yield* projectRepo.folders).filter((p) => p.id !== project.id && pathStartsWith(home(p.repo_path), home(old)))
      if (others.length > 0) {
        return yield* new Conflict({
          reason: "in_use",
          detail: `${old} is also the folder of ${others.length === 1 ? "project" : "projects"} ${others.map((p) => p.name).join(", ")}; move it there, or set each project's new path without moving`,
        })
      }
      if (Option.isSome(yield* Effect.option(fs.readLink(old)))) {
        const target = (yield* realPath(old)) ?? "a missing folder"
        return yield* repoPath(`${old} is a link to ${target}; set the repository path to the folder itself instead of moving the link`)
      }
      if (!(yield* isDir(old))) {
        return yield* repoPath(`${old} doesn't exist, so there's nothing to move; if the folder has already moved, set its new path without moving`)
      }
      if (yield* exists(to)) return yield* repoPath(`${to} already exists`)
      const parent = path.dirname(to)
      if (!(yield* isDir(parent)) || samePath(parent, to)) return yield* repoPath(`${to}'s parent folder doesn't exist`)
      if (pathStartsWith(to, old)) return yield* repoPath(`${to} is inside ${old}`)
      const n = threads.filter((t) => t.running).length
      if (n > 0) {
        return yield* new Conflict({
          reason: "agent_running",
          detail: `${n} of the project's agents ${n === 1 ? "is" : "are"} running; stop ${n === 1 ? "it" : "them"} before moving its folder`,
        })
      }
      return yield* Effect.void
    })

    const checkSameRepo = Effect.fnUntraced(function* (project: Project, to: string, threads: ReadonlyArray<Task>, map: Mapping) {
      const old = project.repo_path
      const a = yield* realPath(old)
      if (a !== null && a === (yield* realPath(to))) return yield* Effect.void
      const notIt = (why: string) => repoPath(`${to} doesn't look like the project's repository: ${why}`)
      if ((yield* exists(old)) && (yield* isGitRoot(old))) {
        return yield* repoPath(`${to} isn't the project's repository folder, which is still at ${project.repo_path}`)
      }
      const worktrees: Array<string> = []
      for (const t of threads) {
        const wt = t.worktree_path
        if (wt === null) continue
        const moved = map(wt)
        if ((yield* exists(wt)) || (moved !== null && (yield* exists(moved)))) worktrees.push(wt)
      }
      if (worktrees.length > 0) {
        if (!(yield* isGitRoot(to))) return yield* notIt("it isn't a git repository")
        const listed = yield* worktreeList(to)
        const missing: Array<string> = []
        for (const wt of worktrees) {
          const moved = map(wt)
          const known = listed.has(yield* canonical(wt)) || listed.has(wt) || (moved !== null && listed.has(yield* canonical(moved)))
          if (!known) missing.push(wt)
        }
        if (missing.length === 0) return yield* Effect.void
        return yield* notIt(`it doesn't have the task worktree${missing.length === 1 ? "" : "s"} ${missing.join(", ")}`)
      }
      const roots = yield* projects.repoRoot(project.id)
      if (isHistory(roots)) {
        if (!(yield* isGitRoot(to))) return yield* notIt("it isn't a git repository, and the project's was")
        const theirs = yield* projects.fingerprint(to)
        if (!isHistory(theirs)) return yield* notIt("it has no commits, and the project's repository had")
        const ours = theirs.split(" ")
        if (roots.split(" ").some((r) => ours.includes(r))) return yield* Effect.void
        for (const r of roots.split(" ")) if ((yield* gitQuiet(to, ["merge-base", "--is-ancestor", r, "HEAD"]))?.ok === true) return yield* Effect.void
        return yield* notIt("it has none of the commits the project's history started from")
      }
      const branches = [...new Set(threads.flatMap((t) => (t.branch === null ? [] : [t.branch])))]
      if (branches.length === 0) {
        const fix = (yield* exists(old))
          ? "To move the project's folder, move it with the board to a path that doesn't exist yet; to use that folder, add it as a new project"
          : "Move the folder back and move it with the board instead, or add it as a new project"
        return yield* repoPath(
          `can't tell whether ${to} is the same folder as the project's (${project.repo_path}): the board has no record of its git history. ${fix}`,
        )
      }
      for (const b of branches) if ((yield* gitQuiet(to, ["rev-parse", "--verify", "--quiet", `refs/heads/${b}`]))?.ok === true) return yield* Effect.void
      return yield* notIt("it has none of its tasks' branches")
    })

    const check = Effect.fn("Relocation.check")(function* (project: Project, given: string, moveFolder: boolean): Effect.fn.Return<void, Invalid | Conflict> {
      const to = home(given)
      if (!path.isAbsolute(to)) return yield* repoPath(`the repository path must be absolute (got ${given})`)
      const threads = yield* rows.threads(project.id)
      if (moveFolder) return yield* checkMove(project, to, threads)
      if (!(yield* isDir(to))) return yield* repoPath(`${to} isn't a folder`)
      const n = yield* canonical(to)
      return yield* checkSameRepo(project, n, threads, mapping(yield* oldFolders(project.repo_path), n))
    })

    const commonDir = (repo: string) =>
      Effect.map(gitQuiet(repo, ["rev-parse", "--path-format=absolute", "--git-common-dir"]), (o) => (o?.ok === true ? o.stdout.trim() : null))

    const relinkGit = Effect.fnUntraced(function* (common: string, map: Mapping, worktrees: ReadonlyArray<string>) {
      const fix = Effect.fnUntraced(function* (file: string, prefix: string) {
        const text = yield* readText(file)
        if (text === null) return
        const t = text.trimEnd()
        if (!t.startsWith(prefix)) return
        const old = t.slice(prefix.length)
        const n = map(old)
        if (n === null || samePath(n, old)) return
        yield* fs.writeFileString(file, `${prefix}${n}\n`).pipe(Effect.catch((e) => Effect.logWarning(`pointing ${file} at ${n}: ${e.message}`)))
      })
      for (const wt of worktrees) yield* fix(`${wt}/.git`, "gitdir: ")
      for (const d of yield* readDir(`${common}/worktrees`)) yield* fix(`${d}/gitdir`, "")
    })

    const findModules = (dir: string): Effect.Effect<ReadonlyArray<string>> =>
      Effect.gen(function* () {
        const out: Array<string> = []
        for (const e of yield* readDir(dir)) {
          if (!(yield* isDir(e))) continue
          if ((yield* isFile(`${e}/HEAD`)) && (yield* isFile(`${e}/config`))) out.push(...(yield* findModules(`${e}/modules`)), e)
          else out.push(...(yield* findModules(e)))
        }
        return out
      })

    const relinkSubmodules = Effect.fnUntraced(function* (repo: string, common: string, map: Mapping, from: ReadonlyArray<string>) {
      const modules = [...(yield* findModules(`${common}/modules`))]
      for (const d of yield* readDir(`${common}/worktrees`)) modules.push(...(yield* findModules(`${d}/modules`)))
      const old = from[from.length - 1]
      if (old === undefined) return
      for (const module of modules) {
        const configFile = `${module}/config`
        const o = yield* gitQuiet(repo, ["config", "-f", configFile, "--get", "core.worktree"])
        if (o === null || !o.ok) continue
        const wtree = o.stdout.trim()
        const inside = stripPathPrefix(module, repo)
        const at = normalize(path.join(inside !== null ? path.join(old, inside) : module, wtree))
        const checkout = map(at) ?? at
        const gitfile = `${checkout}/.git`
        const text = yield* readText(gitfile)
        if (text === null || !text.trimEnd().startsWith("gitdir: ")) continue
        const linked = text.trimEnd().slice("gitdir: ".length)
        if (!samePath(normalize(path.isAbsolute(linked) ? linked : path.join(checkout, linked)), module)) {
          yield* fs
            .writeFileString(gitfile, `gitdir: ${path.relative(checkout, module)}\n`)
            .pipe(Effect.catch((e) => Effect.logWarning(`pointing ${gitfile} at ${module}: ${e.message}`)))
        }
        if (!samePath(normalize(path.isAbsolute(wtree) ? wtree : path.join(module, wtree)), checkout)) {
          const set = yield* gitQuiet(repo, ["config", "-f", configFile, "core.worktree", path.relative(module, checkout)])
          if (set !== null && !set.ok) yield* Effect.logWarning(`pointing ${module} at ${checkout}: ${set.stderr.trim()}`)
        }
      }
    })

    const copyNewer = (from: string, to: string): Effect.Effect<void, PlatformError.PlatformError> =>
      Effect.gen(function* () {
        const st = yield* fs.stat(from)
        if (st.type === "Directory") {
          yield* fs.makeDirectory(to, { recursive: true })
          for (const name of yield* fs.readDirectory(from)) yield* copyNewer(`${from}/${name}`, `${to}/${name}`)
          return
        }
        const mtime = Option.getOrNull(st.mtime)
        const there = yield* Effect.option(fs.stat(to))
        const theirs = Option.isSome(there) ? Option.getOrNull(there.value.mtime) : null
        if (theirs !== null && mtime !== null && theirs.getTime() >= mtime.getTime()) return
        yield* fs.makeDirectory(path.dirname(to), { recursive: true })
        yield* fs.copyFile(from, to)
        if (mtime !== null) yield* fs.utimes(to, mtime, mtime)
      })

    const conversationDir = Effect.fnUntraced(function* (t: Task, session: string) {
      let cfg = t.claude_config_id === null ? null : Option.getOrNull(yield* configs.get(t.claude_config_id))
      if (cfg === null && t.claude_config_id !== null) {
        const project = t.project_id === null ? null : yield* taskRepo.project(t.project_id)
        const [first] = yield* taskRepo.configs(t.profile_id, project)
        cfg = first === undefined ? null : Option.getOrNull(yield* configs.get(first))
      }
      if (cfg !== null && cfg.agent !== "claude") return null
      const current = cfg === null || cfg.config_dir.trim() === "" ? null : cfg.config_dir.trim()
      const was = (yield* rows.sessionConfigDir(t.id, session))?.trim() ?? null
      let dir = current
      if (was !== null && was !== (current ?? "")) dir = was === "" ? null : (yield* exists(home(was))) ? was : current
      return home(dir ?? config.agentEnv["CLAUDE_CONFIG_DIR"] ?? "~/.claude")
    })

    const copySession = Effect.fnUntraced(function* (t: Task, from: ReadonlyArray<string>, to: string) {
      const sid = t.session_id
      if (sid === null) return
      const dir = yield* conversationDir(t, sid)
      if (dir === null) return
      const dest = `${dir}/projects/${claudeProjectDir(to)}`
      for (const f of from) {
        const src = `${dir}/projects/${claudeProjectDir(f)}`
        if (src === dest || !(yield* exists(`${src}/${sid}.jsonl`))) continue
        for (const name of [`${sid}.jsonl`, sid]) {
          if (!(yield* exists(`${src}/${name}`))) continue
          yield* copyNewer(`${src}/${name}`, `${dest}/${name}`).pipe(
            Effect.catchCause((cause) => Effect.logWarning(`copying ${src}/${name} to ${dest}/${name}`, cause)),
          )
        }
        return
      }
    })

    const worktreeFolder = (project: Project, task: Task): string | null =>
      task.worktree_path ?? (task.branch === null ? null : `${home(project.worktrees_root)}/${folderName(project, task)}`)

    const moveDir = (old: string, to: string) =>
      fs
        .rename(old, to)
        .pipe(
          Effect.mapError((e) =>
            repoPath(
              `moving ${old} to ${to}: ${e.message}${e.message.includes("EXDEV") ? " (it's on another filesystem: move it yourself, then set the new path)" : ""}`,
            ),
          ),
        )

    const change = Effect.fnUntraced(function* (project: Project, given: string, moveFolder: boolean) {
      yield* check(project, given, moveFolder)
      const to = home(given)
      const old = project.repo_path
      const from = yield* oldFolders(old)
      const threads = yield* rows.threads(project.id)
      if (moveFolder) yield* moveDir(old, to)
      const n = yield* canonical(to)
      const map = mapping(from, n)
      const moved: Array<string> = []
      for (const t of threads) {
        const wt = t.worktree_path
        if (wt === null) continue
        const dest = map(wt)
        if (dest === null || samePath(dest, wt)) continue
        yield* tasks.change(t.id, () => ({ worktree_path: dest }), Actor.board).pipe(Effect.ignore)
        moved.push(dest)
      }
      if (yield* isGitRoot(n)) {
        const repaired = yield* g.run(n, ["worktree", "repair", ...moved]).pipe(Effect.result)
        if (repaired._tag === "Failure") yield* Effect.logWarning(`git worktree repair in ${n}: ${repaired.failure.message}`)
        else if (!repaired.success.ok) yield* Effect.logWarning(`git worktree repair in ${n}: ${repaired.success.stderr.trim()}`)
        const worktrees = threads.flatMap((t) => (t.worktree_path === null ? [] : [map(t.worktree_path) ?? t.worktree_path]))
        const common = (yield* commonDir(n)) ?? `${n}/.git`
        yield* relinkGit(common, map, worktrees)
        for (const wt of worktrees) {
          yield* relink({ git: g, fs }, wt, project.link_folders, map).pipe(
            Effect.catchCause((cause) => Effect.logWarning(`relinking the folders in ${wt}`, cause)),
          )
        }
        yield* relinkSubmodules(n, common, map, from)
      }
      const inside = (p: string): string | null => {
        const dest = map(p)
        return dest !== null && dest !== p ? dest : null
      }
      const scratch = inside(project.scratch_path)
      for (const t of threads) {
        yield* copySession(t, from, n)
        const ownerId = t.kind === "review" ? t.parent_id : t.id
        const owner = threads.find((o) => ownerId !== null && o.id === ownerId)
        const was = owner === undefined ? null : worktreeFolder(project, owner)
        if (was !== null) {
          const dest = map(was)
          if (dest !== null && !samePath(dest, was)) yield* copySession(t, [was], dest)
        }
      }
      if (scratch !== null) {
        for (const t of yield* rows.inWorkDir(project.scratch_path)) {
          yield* copySession(t, [project.scratch_path], scratch)
          yield* tasks.change(t.id, () => ({ work_dir: scratch }), Actor.board).pipe(Effect.ignore)
        }
      }
      return {
        repo_path: n,
        worktrees_root: inside(project.worktrees_root),
        scratch_path: scratch,
        repo_root: yield* projects.fingerprint(n),
      } satisfies Relocated
    })

    const update = Effect.fn("Relocation.update")(function* (
      id: ProjectId,
      patch: ProjectPatch,
    ): Effect.fn.Return<Project, ProjectNotFound | Invalid | Conflict> {
      const before = yield* projects.get(id)
      const given = patch.repo_path?.trim()
      const changes = given !== undefined && home(given) !== before.repo_path
      if (patch.move_repo === true && !changes) {
        return yield* new Invalid({ field: "move_repo", reason: "move_repo needs a new repo_path to move the folder to" })
      }
      if (!changes) {
        const { move_repo: _move, ...rest } = patch
        return yield* projects.update(id, rest)
      }
      return yield* moving(id)(projects.relocate(id, patch, (p) => change(p, given, patch.move_repo === true)))
    })

    return { update, check, hold, settled, worktreeList, isMoving: (project: ProjectId) => Effect.map(Ref.get(state), (s) => s.moving.has(project)) }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
