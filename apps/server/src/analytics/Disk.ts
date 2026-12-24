import { Clock, Context, Effect, FileSystem, Layer, Option, Path, Schema, Semaphore } from "effect"
import { DiskSize, NotFound, Unavailable } from "@huntaway/contracts"
import type { DiskProject, DiskReport, DiskWorktree, ProfileId } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AnalyticsRepo } from "./AnalyticsRepo.ts"

export const RUNS_KEPT_DAYS = 14

type Walk = { readonly root: string; readonly skip: ReadonlyArray<string> }
const allocated = (info: FileSystem.File.Info) => Number(Option.getOrElse(info.blocks, () => 0n)) * 512
const whole = (w: { readonly path: string }): Walk => ({ root: w.path, skip: [] })
const walkKey = (w: Walk) => `${w.root}\u0000${w.skip.join("\u0000")}`
const encodeWalks = Schema.encodeEffect(Schema.fromJsonString(Schema.Array(Schema.Struct({ root: Schema.String, skip: Schema.Array(Schema.String) }))))
const decodeSizes = Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Array(Schema.NullOr(DiskSize))))
const unmeasured = (reason: string) => new Unavailable({ what: "disk usage", reason })
const workerFile = decodeURIComponent(new URL(`../disk-worker.${import.meta.url.endsWith(".js") ? "js" : "ts"}`, import.meta.url).pathname)
const ZERO: DiskSize = { bytes: 0, files: 0 }
const add = (a: DiskSize, b: DiskSize): DiskSize => ({ bytes: a.bytes + b.bytes, files: a.files + b.files })

export class Disk extends Context.Service<Disk>()("huntaway-server/analytics/Disk", {
  make: Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const repo = yield* AnalyticsRepo
    const dataDir = yield* DataDir
    const proc = yield* Proc
    const config = yield* ServerConfig
    // Every profile's report is asked for at once under All: one walk at a time keeps the threads to one worker's.
    const walking = yield* Semaphore.make(1)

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

    /** Each folder's size, in order (null for one that isn't there), measured by `disk-worker.ts` in a process of its own. */
    const measure = Effect.fnUntraced(function* (walks: ReadonlyArray<Walk>) {
      const stdin = yield* encodeWalks(walks.map((w) => ({ root: clean(w.root), skip: w.skip.map(clean) }))).pipe(Effect.orDie)
      const done = yield* walking
        .withPermit(proc.run(config.nodeBin, ["--disable-warning=ExperimentalWarning", workerFile], { stdin, timeout: "30 minutes" }))
        .pipe(Effect.mapError((e) => unmeasured(`the measuring process failed: ${e.reason}`)))
      if (done.code !== 0) {
        yield* Effect.logWarning(`disk-worker exited with ${done.code}: ${done.stderr.trim().slice(-2000)}`)
        const why = done.stderr.split("\n").find((l) => /error/i.test(l))
        return yield* unmeasured(`the measuring process exited with ${done.code}${why === undefined ? "" : `: ${why.trim().slice(0, 200)}`}`)
      }
      return yield* decodeSizes(done.stdout).pipe(Effect.mapError(() => unmeasured("the measuring process gave an answer that can't be read")))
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
      const owned = new Set(yield* Effect.forEach(yield* repo.ownedPaths, canonical, { concurrency: 16 }))
      const byProject = new Map<string | null, Array<Walk>>()
      for (const r of yield* repo.profileRuns(profile)) {
        const run = { root: dataDir.runDir(r.id), skip: [] }
        const others = byProject.get(r.project_id)
        if (others === undefined) byProject.set(r.project_id, [run])
        else others.push(run)
      }
      // Every folder first, measured together: the worker shares them between its threads.
      const plans = yield* Effect.forEach(
        yield* repo.diskProjects(profile),
        Effect.fnUntraced(function* (p) {
          const tasks = yield* Effect.filter(yield* repo.worktrees(p.id), (t) => isDir(t.path), { concurrency: 16 })
          const repoGit = yield* gitDir(p.repo_path)
          const common = repoGit === null ? null : yield* commonDir(repoGit)
          const isStray = Effect.fnUntraced(function* (d: string, of: string) {
            return (yield* isDir(d)) && !owned.has(yield* canonical(d)) && (yield* linkedWorktreeOf(d, of))
          })
          const inRoot = common === null ? [] : (yield* readNames(p.worktrees_root)).map((name) => path.join(p.worktrees_root, name))
          const stray = common === null ? [] : (yield* Effect.filter(inRoot, (d) => isStray(d, common), { concurrency: 16 })).toSorted()
          const projectDir = dataDir.projectDir(p.id)
          const wtPaths = [...tasks.map((t) => t.path), ...stray]
          const separate = [...wtPaths, p.worktrees_root, dataDir.root, projectDir, p.scratch_path]
          const git = path.join(p.repo_path, ".git")
          const other: Array<Walk> = [{ root: projectDir, skip: nested(projectDir, [...wtPaths, p.worktrees_root]) }]
          if (!within(p.scratch_path, projectDir)) other.push({ root: p.scratch_path, skip: nested(p.scratch_path, wtPaths) })
          return {
            p,
            repo: { root: p.repo_path, skip: [...nested(p.repo_path, separate), clean(git)] },
            git: { root: git, skip: nested(git, separate) },
            worktrees: [
              ...tasks.map((t) => ({ task_id: t.id, kind: t.kind, number: t.number, title: t.title, status: t.status, path: t.path })),
              ...stray.map((s) => ({ task_id: null, kind: null, number: null, title: null, status: null, path: s })),
            ],
            other,
            runs: byProject.get(p.id) ?? [],
          }
        }),
        { concurrency: 4 },
      )
      const scratch: Walk = { root: path.join(dataDir.profileDir(profile), "scratch"), skip: [] }
      const backups: Walk = { root: dataDir.backups, skip: [] }
      const loose = byProject.get(null) ?? []
      const walks = new Map<string, Walk>()
      for (const w of [
        ...plans.flatMap((x) => [x.repo, x.git, ...x.worktrees.map(whole), ...x.other]),
        scratch,
        backups,
        ...loose,
        ...plans.flatMap((x) => x.runs),
      ]) {
        walks.set(walkKey(w), w)
      }
      const measured = yield* measure([...walks.values()])
      const sizes = new Map([...walks.keys()].map((key, i) => [key, measured[i] ?? null]))
      const size = (w: Walk) => sizes.get(walkKey(w)) ?? null
      const sum = (of: ReadonlyArray<Walk>) => of.reduce((total, w) => add(total, size(w) ?? ZERO), ZERO)
      const projects = plans.map((x): DiskProject => {
        const [repoSize, gitSize] = [size(x.repo), size(x.git)]
        return {
          id: x.p.id,
          name: x.p.name,
          key: x.p.key,
          repo_path: x.p.repo_path,
          repo: repoSize === null ? null : add(repoSize, gitSize ?? ZERO),
          git: gitSize,
          worktrees: x.worktrees.map((w): DiskWorktree => ({ ...w, size: size(whole(w)) ?? ZERO })).toSorted((a, b) => b.size.bytes - a.size.bytes),
          other: sum(x.other),
          runs: sum(x.runs),
        }
      })
      let database = 0
      for (const f of [dataDir.database, `${dataDir.database}-wal`]) {
        const info = yield* Effect.option(fs.stat(f))
        if (Option.isSome(info)) database += allocated(info.value)
      }
      const out: DiskReport = {
        projects,
        scratch: size(scratch) ?? ZERO,
        runs: sum(loose),
        runs_kept_days: RUNS_KEPT_DAYS,
        database,
        backups: size(backups),
        filesystem: yield* filesystem,
        elapsed_ms: (yield* Clock.currentTimeMillis) - started,
      }
      return out
    })

    return { report, measure }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
