import { Clock, Context, Effect, FileSystem, Layer, Option, Path } from "effect"
import { NotFound } from "@huntaway/contracts"
import type { DiskProject, DiskReport, DiskSize, DiskWorktree, ProfileId } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { AnalyticsRepo } from "./AnalyticsRepo.ts"
import type { WorktreeRow } from "./AnalyticsRepo.ts"

export const RUNS_KEPT_DAYS = 14

type Walk = { readonly root: string; readonly skip: ReadonlyArray<string> }
const allocated = (info: FileSystem.File.Info) => Number(Option.getOrElse(info.blocks, () => 0n)) * 512
const ZERO: DiskSize = { bytes: 0, files: 0 }
const add = (a: DiskSize, b: DiskSize): DiskSize => ({ bytes: a.bytes + b.bytes, files: a.files + b.files })

export class Disk extends Context.Service<Disk>()("huntaway-server/analytics/Disk", {
  make: Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const repo = yield* AnalyticsRepo
    const dataDir = yield* DataDir
    const proc = yield* Proc

    const clean = (p: string) => {
      const n = path.normalize(p)
      return n.length > 1 ? n.replace(/\/+$/, "") : n
    }
    const within = (inner: string, outer: string) => {
      const i = clean(inner)
      const o = clean(outer)
      return i === o || i.startsWith(o === "/" ? "/" : `${o}/`)
    }
    const nested = (root: string, others: ReadonlyArray<string>) =>
      [...new Set(others.filter((o) => within(o, root) && clean(o) !== clean(root)).map(clean))].toSorted()
    const canonical = (p: string) => fs.realPath(p).pipe(Effect.orElseSucceed(() => clean(p)))
    const readNames = (dir: string) => fs.readDirectory(dir).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
    const isDir = (p: string) =>
      fs.stat(p).pipe(
        Effect.map((i) => i.type === "Directory"),
        Effect.orElseSucceed(() => false),
      )
    const resolveRel = (base: string, target: string) => (target.startsWith("/") ? target : path.join(base, target))

    const dirSize = Effect.fnUntraced(function* (root: string, skip: ReadonlyArray<string>) {
      const top = yield* Effect.option(fs.lstat(root))
      if (Option.isNone(top) || top.value.type !== "Directory") return null
      const skipped = new Set(skip.map(clean))
      const seen = new Set<string>()
      let bytes = 0
      let files = 0
      const stack = [root]
      for (let dir = stack.pop(); dir !== undefined; dir = stack.pop()) {
        const here = dir
        const infos = yield* Effect.forEach(
          yield* readNames(dir),
          (name) => Effect.option(Effect.map(fs.lstat(path.join(here, name)), (info) => [path.join(here, name), info] as const)),
          { concurrency: 16 },
        )
        for (const found of infos) {
          if (Option.isNone(found)) continue
          const [p, info] = found.value
          if (info.type === "Directory") {
            if (!skipped.has(clean(p))) stack.push(p)
            bytes += allocated(info)
            continue
          }
          if (Option.getOrElse(info.nlink, () => 1n) > 1n) {
            const id = `${info.dev}:${Option.getOrElse(info.ino, () => 0n)}`
            if (seen.has(id)) continue
            seen.add(id)
          }
          bytes += allocated(info)
          files += 1
        }
      }
      return { bytes, files }
    })

    const gitDir = Effect.fnUntraced(function* (dir: string) {
      const dotGit = path.join(dir, ".git")
      const info = yield* Effect.option(fs.lstat(dotGit))
      if (Option.isNone(info)) return null
      if (info.value.type === "Directory") return yield* fs.realPath(dotGit).pipe(Effect.orElseSucceed(() => null))
      const line = (yield* fs.readFileString(dotGit).pipe(Effect.orElseSucceed(() => ""))).split("\n").find((l) => l.replace(/\r$/, "").startsWith("gitdir:"))
      return line === undefined ? null : yield* fs.realPath(resolveRel(dir, line.replace(/\r$/, "").slice(7).trim())).pipe(Effect.orElseSucceed(() => null))
    })
    const commonDir = Effect.fnUntraced(function* (git: string) {
      const c = yield* fs.readFileString(path.join(git, "commondir")).pipe(Effect.option)
      return Option.isNone(c) ? git : yield* canonical(resolveRel(git, c.value.trim()))
    })
    const linkedWorktreeOf = Effect.fnUntraced(function* (dir: string, common: string) {
      const g = yield* gitDir(dir)
      return g !== null && within(g, path.join(common, "worktrees")) && (yield* commonDir(g)) === common
    })

    const filesystem = proc.run("df", ["-Pk", dataDir.root], { timeout: "10 seconds" }).pipe(
      Effect.map((r) => {
        const fields = r.code === 0 ? (r.stdout.trim().split("\n").at(-1) ?? "").split(/\s+/) : []
        const total = Number(fields[1])
        const free = Number(fields[3])
        return Number.isFinite(total) && Number.isFinite(free) && fields.length >= 4 ? { total: total * 1024, free: free * 1024 } : null
      }),
      Effect.orElseSucceed(() => null),
    )

    const report = Effect.fn("Disk.report")(function* (profile: ProfileId) {
      if (!(yield* repo.profileExists(profile))) return yield* new NotFound({ what: "profile", id: profile })
      const started = yield* Clock.currentTimeMillis
      const sizes = new Map<string, DiskSize | null>()
      const size = (w: Walk) =>
        Effect.gen(function* () {
          const key = `${w.root}\u0000${w.skip.join("\u0000")}`
          if (sizes.has(key)) return sizes.get(key) ?? null
          const s = yield* dirSize(w.root, w.skip)
          sizes.set(key, s)
          return s
        })
      const sum = (walks: ReadonlyArray<Walk>) =>
        Effect.gen(function* () {
          let total = ZERO
          for (const w of walks) total = add(total, (yield* size(w)) ?? ZERO)
          return total
        })
      const owned = new Set<string>()
      for (const p of yield* repo.ownedPaths) owned.add(yield* canonical(p))
      const byProject = new Map<string | null, Array<string>>()
      for (const r of yield* repo.profileRuns(profile)) {
        const dir = dataDir.runDir(r.id)
        if (yield* isDir(dir)) byProject.set(r.project_id, [...(byProject.get(r.project_id) ?? []), dir])
      }
      const projects: Array<DiskProject> = []
      for (const p of yield* repo.diskProjects(profile)) {
        const tasks: Array<WorktreeRow> = []
        for (const t of yield* repo.worktrees(p.id)) if (yield* isDir(t.path)) tasks.push(t)
        const repoGit = yield* gitDir(p.repo_path)
        const common = repoGit === null ? null : yield* commonDir(repoGit)
        const stray: Array<string> = []
        if (common !== null) {
          for (const name of yield* readNames(p.worktrees_root)) {
            const d = path.join(p.worktrees_root, name)
            if ((yield* isDir(d)) && !owned.has(yield* canonical(d)) && (yield* linkedWorktreeOf(d, common))) stray.push(d)
          }
        }
        stray.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
        const projectDir = dataDir.projectDir(p.id)
        const wtPaths = [...tasks.map((t) => t.path), ...stray]
        const separate = [...wtPaths, p.worktrees_root, dataDir.root, projectDir, p.scratch_path]
        const git = path.join(p.repo_path, ".git")
        const other: Array<Walk> = [{ root: projectDir, skip: nested(projectDir, [...wtPaths, p.worktrees_root]) }]
        if (!within(p.scratch_path, projectDir)) other.push({ root: p.scratch_path, skip: nested(p.scratch_path, wtPaths) })
        const gitSize = yield* size({ root: git, skip: nested(git, separate) })
        const worktrees: Array<DiskWorktree> = []
        for (const t of tasks) {
          worktrees.push({
            task_id: t.id,
            kind: t.kind,
            number: t.number,
            title: t.title,
            status: t.status,
            path: t.path,
            size: (yield* size({ root: t.path, skip: [] })) ?? ZERO,
          })
        }
        for (const s of stray) {
          worktrees.push({ task_id: null, kind: null, number: null, title: null, status: null, path: s, size: (yield* size({ root: s, skip: [] })) ?? ZERO })
        }
        worktrees.sort((a, b) => b.size.bytes - a.size.bytes)
        const repoSize = yield* size({ root: p.repo_path, skip: [...nested(p.repo_path, separate), clean(git)] })
        projects.push({
          id: p.id,
          name: p.name,
          key: p.key,
          repo_path: p.repo_path,
          repo: repoSize === null ? null : add(repoSize, gitSize ?? ZERO),
          git: gitSize,
          worktrees,
          other: yield* sum(other),
          runs: yield* sum((byProject.get(p.id) ?? []).map((root) => ({ root, skip: [] }))),
        })
      }
      let database = 0
      for (const f of [dataDir.database, `${dataDir.database}-wal`]) {
        const info = yield* Effect.option(fs.stat(f))
        if (Option.isSome(info)) database += allocated(info.value)
      }
      const out: DiskReport = {
        projects,
        scratch: (yield* size({ root: path.join(dataDir.profileDir(profile), "scratch"), skip: [] })) ?? ZERO,
        runs: yield* sum((byProject.get(null) ?? []).map((root) => ({ root, skip: [] }))),
        runs_kept_days: RUNS_KEPT_DAYS,
        database,
        backups: yield* dirSize(dataDir.backups, []),
        filesystem: yield* filesystem,
        elapsed_ms: (yield* Clock.currentTimeMillis) - started,
      }
      return out
    })

    return { report, dirSize }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
