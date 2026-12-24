import { useAtomRefresh, useAtomValue } from "@effect/atom-react"
import { mutate, query, STATUSES } from "@huntaway/client"
import { ProjectId, Status, type DiskReport, type DiskSize } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Effect, Exit, Schema } from "effect"
import { Atom } from "effect/reactivity"
import { ChevronDown, RefreshCw, Trash2 } from "lucide-react"
import { useState } from "react"
import { nowMillis } from "../../state/clock"
import { errorText, exitError, useAction } from "../../state/mutation"
import { navigate } from "../../state/route"
import { Button, ConfirmModal, IconButton, localeTimeString } from "../ui"
import { NEUTRAL, PALETTE } from "./analytics/analytics"
import { type Answered, gather, type Target, targetsAtom, useGathered } from "./analytics/useActivity"
import { EmptyBox, StatGrid, Swatch, useTip } from "./chart"

const isStatus = Schema.is(Status)

const projectOf = (p: DiskReport["projects"][number], hostId: string, hostName: string, color: string) => {
  const worktrees = p.worktrees.map((w) => ({
    taskId: w.task_id,
    key: w.number === null ? null : `${p.key}-${w.number}`,
    title: w.title,
    status: isStatus(w.status) ? w.status : null,
    path: w.path,
    size: w.size,
  }))
  const worktreeTotal = worktrees.reduce((n, w) => n + w.size.bytes, 0)
  const runs = p.runs ?? { bytes: 0, files: 0 }
  return {
    id: p.id,
    hostId,
    hostName,
    name: p.name,
    color,
    repoPath: p.repo_path,
    repo: p.repo,
    git: p.git,
    worktrees,
    worktreeTotal,
    other: p.other,
    runs,
    total: (p.repo?.bytes ?? 0) + worktreeTotal + p.other.bytes + runs.bytes,
  }
}

type DProject = ReturnType<typeof projectOf>
type DWorktree = DProject["worktrees"][number]
type Disk = ReturnType<typeof diskOf>
type Reclaimed = { taskId: string; key: string; title: string; removed: boolean; detail: string; bytes: number }

const reclaimable = (w: DWorktree) => w.taskId === null || w.status === "done"
const reclaimTargets = (data: Disk) => data.projects.filter((p) => p.worktrees.some((w) => w.taskId !== null && w.status === "done"))
const statusLabel = (w: DWorktree) => (w.taskId === null ? "No task" : (STATUSES.find((s) => s.id === w.status)?.label ?? ""))
const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`
const baseName = (p: string) =>
  p
    .replace(/[/\\]+$/, "")
    .split(/[/\\]/)
    .pop() ?? p

function bytes(n: number) {
  const units = ["B", "KB", "MB", "GB", "TB"]
  let i = 0
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024
    i++
  }
  return `${i === 0 || n >= 100 ? Math.round(n) : n.toFixed(1)} ${units[i]}`
}

function diskOf(profile: string | null, reports: ReadonlyArray<Answered<DiskReport>>, errors: Array<string>) {
  const projects: DProject[] = []
  const filesystems: Array<{ hostName: string; total: number; free: number; database: number | null; backups: DiskSize | null; runsKeptDays: number | null }> =
    []
  let scratch = 0
  let runs = 0
  let elapsedMs = 0
  let slot = 0
  const seenFs = new Set<string>()
  for (const { target, report } of reports) {
    for (const p of report.projects) projects.push(projectOf(p, target.host, target.hostName, PALETTE[slot++] ?? NEUTRAL))
    scratch += report.scratch.bytes
    runs += report.runs?.bytes ?? 0
    elapsedMs = Math.max(elapsedMs, report.elapsed_ms)
    if (report.filesystem && !seenFs.has(target.host)) {
      seenFs.add(target.host)
      filesystems.push({
        hostName: target.hostName,
        ...report.filesystem,
        database: profile === null ? (report.database ?? null) : null,
        backups: profile === null ? (report.backups ?? null) : null,
        runsKeptDays: report.runs_kept_days ?? null,
      })
    }
  }
  projects.sort((a, b) => b.total - a.total)
  return { projects, scratch, runs, filesystems, errors, elapsedMs, answered: reports.length > 0 }
}

const diskAtom = Atom.family((key: { readonly profile: string | null; readonly targets: ReadonlyArray<Target> }) =>
  gather(
    key.targets,
    (t) => query("analytics.diskUsage", t.host, { profile_id: t.profileId }),
    (answered, errors) => ({ disk: diskOf(key.profile, answered, errors), at: nowMillis() }),
  ).pipe(Atom.keepAlive),
)

const PARTS = [
  { id: "repo", label: "Repository", opacity: 1 },
  { id: "worktrees", label: "Worktrees", opacity: 0.6 },
  { id: "runs", label: "Agent runs", opacity: 0.38 },
  { id: "other", label: "Scratch & data", opacity: 0.2 },
] as const

const partBytes = (p: DProject) => ({ repo: p.repo?.bytes ?? 0, worktrees: p.worktreeTotal, runs: p.runs.bytes, other: p.other.bytes })

export function DiskUsage({ profile = null }: { profile?: string | null }) {
  const atom = diskAtom({ profile, targets: useAtomValue(targetsAtom(profile)) })
  const { data: measured, loading } = useGathered(atom)
  const reload = useAtomRefresh(atom)
  const data = measured?.disk ?? null
  const at = measured?.at ?? null
  const [confirming, setConfirming] = useState(false)
  const [reclaimed, setReclaimed] = useState<{ results: Reclaimed[]; errors: string[] } | null>(null)
  const [, run] = useAction()
  const targets = data ? reclaimTargets(data) : []

  const reclaim = () =>
    run(
      Effect.forEach(
        targets,
        (p) =>
          mutate("projects.removeMergedWorktrees", p.hostId, { id: ProjectId.make(p.id) }).pipe(
            Effect.map((removed) => ({
              results: removed.map((r): Reclaimed => {
                const w = p.worktrees.find((x) => x.taskId === r.task_id)
                return { taskId: r.task_id, key: w?.key ?? `#${r.number}`, title: r.title, removed: r.removed, detail: r.detail, bytes: w?.size.bytes ?? 0 }
              }),
              error: null,
            })),
            Effect.catch((e) => Effect.succeed({ results: [], error: `${p.name}: ${errorText(e)}` })),
          ),
        { concurrency: "unbounded" },
      ),
    ).then((exit) => {
      const failed = exitError(exit)
      if (failed !== null) throw new Error(failed)
      if (Exit.isSuccess(exit)) {
        setReclaimed({ results: exit.value.flatMap((r) => r.results), errors: exit.value.flatMap((r) => (r.error === null ? [] : [r.error])) })
      }
    })

  return (
    <>
      <div className="flex flex-wrap items-center gap-2 border-b border-line px-5 py-2">
        <span className="text-[12px] text-faint">
          {loading
            ? "Measuring…"
            : data?.answered && at
              ? `Measured at ${localeTimeString(at, { hour: "numeric", minute: "2-digit" }, [])}, in ${data.elapsedMs < 1000 ? `${data.elapsedMs} ms` : `${(data.elapsedMs / 1000).toFixed(1)}s`}`
              : ""}
        </span>
        <div className="ml-auto flex items-center gap-2">
          <Button size="sm" disabled={loading || targets.length === 0} onClick={() => setConfirming(true)}>
            <Trash2 size={12} /> Reclaim space
          </Button>
          <IconButton title="Measure again" onClick={reload}>
            <RefreshCw size={14} className={clsx(loading && "animate-spin")} />
          </IconButton>
        </div>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-6xl space-y-6 p-6">
          {data?.errors.map((e) => (
            <div key={e} className="rounded-md border border-amber-500/25 bg-amber-500/10 px-3 py-2 text-[12.5px] text-amber-200">
              {e}
            </div>
          ))}
          {reclaimed && <ReclaimedList reclaimed={reclaimed} onClose={() => setReclaimed(null)} />}
          {data && (data.answered || data.errors.length === 0) && (
            <>
              <Tiles data={data} />
              <Bars projects={data.projects} />
              <ProjectTable data={data} />
            </>
          )}
          <p className="text-[11.5px] leading-relaxed text-faint">
            Sizes are the space files take up on disk, as <span className="font-mono">du</span> counts them. Worktrees share their repository's{" "}
            <span className="font-mono">.git</span> folder, which counts toward the repository. Worktrees of done tasks, and worktrees of a project's repository
            in its worktrees folder that no task on the host has, can usually go: Reclaim space removes the merged, clean worktrees of done tasks, or remove a
            task's worktree from its details. Agent runs are the folders with each run's output and logs, which a host removes some days after the run ends, and
            with its task.
            {profile !== null && " A host's database and its backups hold every profile's data, so they're counted under All."}
            {data?.filesystems.map((f) => (
              <span key={f.hostName} className="block">
                {f.hostName}'s data disk: {bytes(f.free)} free of {bytes(f.total)}.{f.database != null && ` Its database takes ${bytes(f.database)}.`}
                {f.backups != null &&
                  f.backups.files > 0 &&
                  ` ${f.backups.files === 1 ? "A backup of it, made when its version changed, takes" : `${f.backups.files} backups of it, made when its version changed, take`} ${bytes(f.backups.bytes)} (in the backups folder of its data dir, where older ones can be deleted).`}
                {f.runsKeptDays != null && ` It keeps a run's folder for ${plural(f.runsKeptDays, "day")} after the run ends.`}
              </span>
            ))}
          </p>
        </div>
      </div>
      {confirming && (
        <ConfirmModal
          title="Reclaim space"
          width="max-w-lg"
          body={
            <>
              <p>
                Removes the worktrees of done tasks in {plural(targets.length, "project")} whose work is merged and that have no uncommitted or untracked files
                (ignored files, such as build output, go with them). The tasks and branches are kept, and a task's worktree is set up again if its agent runs
                again.
              </p>
              <p>Worktrees that aren't merged, or that have changes in them, are left alone and listed with the reason.</p>
            </>
          }
          action="Reclaim space"
          danger
          onConfirm={reclaim}
          onClose={() => setConfirming(false)}
        />
      )}
    </>
  )
}

function ReclaimedList({ reclaimed, onClose }: { reclaimed: { results: Reclaimed[]; errors: string[] }; onClose: () => void }) {
  const { results, errors } = reclaimed
  const removed = results.filter((r) => r.removed)
  return (
    <div className="space-y-2 rounded-md border border-line bg-panel/60 px-3 py-2 text-[12.5px]">
      <div className="flex items-center gap-2">
        <span className="font-medium">
          {results.length === 0 ? "No done tasks have worktrees." : `Removed ${removed.length}, kept ${results.length - removed.length}`}
          {removed.length > 0 && `, freeing ${bytes(removed.reduce((n, r) => n + r.bytes, 0))}`}
        </span>
        <button className="ml-auto text-[11.5px] text-faint hover:text-fg" onClick={onClose}>
          Dismiss
        </button>
      </div>
      {errors.map((e) => (
        <div key={e} className="text-red-300">
          {e}
        </div>
      ))}
      <ul className="space-y-0.5 text-[12px]">
        {results.map((r) => (
          <li key={r.taskId} className="flex gap-2">
            <span className={clsx("shrink-0 font-mono", r.removed ? "text-emerald-400" : "text-faint")}>{r.key}</span>
            <span className="min-w-0 truncate">{r.title}</span>
            <span className="ml-auto max-w-[55%] shrink-0 truncate text-faint" title={r.detail}>
              {r.removed ? `removed, ${bytes(r.bytes)}` : `kept: ${r.detail}`}
            </span>
          </li>
        ))}
      </ul>
    </div>
  )
}

function Tiles({ data }: { data: Disk }) {
  const sum = (f: (p: DProject) => number) => data.projects.reduce((n, p) => n + f(p), 0)
  const worktrees = data.projects.flatMap((p) => p.worktrees)
  const spare = worktrees.filter(reclaimable)
  const dbs = data.filesystems.reduce((n, f) => n + (f.database ?? 0), 0)
  return (
    <StatGrid
      cols="grid-cols-2 md:grid-cols-3 xl:grid-cols-5"
      items={[
        ["Total", bytes(sum((p) => p.total) + data.scratch + data.runs), `${plural(data.projects.length, "project")}, scratch included`, true],
        ["Repositories", bytes(sum((p) => p.repo?.bytes ?? 0)), `${bytes(sum((p) => p.git?.bytes ?? 0))} of it in .git`],
        ["Worktrees", bytes(sum((p) => p.worktreeTotal)), plural(worktrees.length, "worktree")],
        ["Agent runs", bytes(sum((p) => p.runs.bytes) + data.runs), dbs ? `Output and logs; the database takes ${bytes(dbs)}` : "Output and logs"],
        ["Reclaimable", bytes(spare.reduce((n, w) => n + w.size.bytes, 0)), `${plural(spare.length, "worktree")} of done tasks or no task`],
      ]}
    />
  )
}

const PartSwatch = ({ color, opacity }: { color: string; opacity: number }) => (
  <span className="inline-flex" style={{ opacity }}>
    <Swatch color={color} />
  </span>
)

function Bars({ projects }: { projects: DProject[] }) {
  const { bind, node } = useTip()
  const max = Math.max(1, ...projects.map((p) => p.total))
  if (projects.length === 0) return <EmptyBox>No projects</EmptyBox>
  return (
    <section>
      <h2 className="mb-2 text-[13px] font-medium">By project</h2>
      <div className="space-y-1.5 rounded-lg border border-line bg-panel/60 p-4">
        {projects.map((p) => {
          const pb = partBytes(p)
          const parts = PARTS.filter((part) => pb[part.id] > 0)
          return (
            <div
              key={`${p.hostId}:${p.id}`}
              className="flex cursor-default items-center gap-3 rounded-sm py-0.5 hover:bg-white/[0.03]"
              {...bind(() => (
                <>
                  <div className="mb-1 flex items-center gap-1.5 font-medium">
                    <Swatch color={p.color} /> {p.name}
                  </div>
                  {PARTS.map((part) => (
                    <div key={part.id} className="flex items-center gap-1.5">
                      <PartSwatch color={p.color} opacity={part.opacity} />
                      <span className="min-w-0 flex-1 text-muted">{part.label}</span>
                      <span className="pl-3 tabular-nums">{bytes(pb[part.id])}</span>
                    </div>
                  ))}
                  <div className="mt-1 border-t border-line pt-1 text-right tabular-nums">{bytes(p.total)}</div>
                </>
              ))}
            >
              <span className="w-40 shrink-0 truncate text-[12px] text-muted">{p.name}</span>
              <div className="flex h-3.5 min-w-0 flex-1">
                <div className="flex h-full gap-[2px]" style={{ width: `${(p.total * 100) / max}%` }}>
                  {parts.map((part, i) => (
                    <div
                      key={part.id}
                      className={clsx("h-full", i === parts.length - 1 && "rounded-r-[4px]")}
                      style={{ flex: pb[part.id], minWidth: 2, background: p.color, opacity: part.opacity }}
                    />
                  ))}
                </div>
              </div>
              <span className="w-16 shrink-0 text-right text-[12px] tabular-nums">{bytes(p.total)}</span>
            </div>
          )
        })}
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 pt-2 text-[11.5px] text-muted">
          {PARTS.map((part) => (
            <span key={part.id} className="flex items-center gap-1.5">
              <PartSwatch color="#c8c8d0" opacity={part.opacity} /> {part.label}
            </span>
          ))}
          <span className="text-faint">in each project's colour</span>
        </div>
      </div>
      {node}
    </section>
  )
}

function ProjectTable({ data }: { data: Disk }) {
  const [open, setOpen] = useState<Record<string, boolean>>({})
  const manyHosts = new Set(data.projects.map((p) => p.hostId)).size > 1
  if (data.projects.length === 0) return null
  const extraRows: Array<[string, number]> = [
    ["Group tasks and old scratch chats", data.scratch],
    ["Agent runs of group tasks and scratch chats", data.runs],
  ]
  return (
    <section>
      <h2 className="mb-2 text-[13px] font-medium">Projects and worktrees</h2>
      <div className="overflow-hidden rounded-lg border border-line">
        <table className="w-full text-[12.5px]">
          <thead className="bg-panel text-left text-[11.5px] text-faint">
            <tr>
              <th className="px-3 py-2 font-normal">Folder</th>
              <th className="hidden w-36 px-3 py-2 font-normal md:table-cell">Task status</th>
              <th className="w-24 px-3 py-2 text-right font-normal">Files</th>
              <th className="w-24 px-3 py-2 text-right font-normal">Size</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line">
            {data.projects.map((p) => {
              const id = `${p.hostId}:${p.id}`
              const isOpen = open[id] ?? data.projects.length === 1
              const files = (p.repo?.files ?? 0) + p.worktrees.reduce((n, w) => n + w.size.files, 0) + p.runs.files + p.other.files
              return (
                <ProjectRows
                  key={id}
                  p={p}
                  open={isOpen}
                  onToggle={() => setOpen({ ...open, [id]: !isOpen })}
                  files={files}
                  host={manyHosts ? p.hostName : null}
                />
              )
            })}
            {extraRows
              .filter(([, n]) => n > 0)
              .map(([label, n]) => (
                <tr key={label} className="bg-panel/60">
                  <td className="px-3 py-2 pl-9 text-muted">{label}</td>
                  <td className="hidden md:table-cell" />
                  <td />
                  <td className="px-3 py-2 text-right tabular-nums">{bytes(n)}</td>
                </tr>
              ))}
          </tbody>
        </table>
      </div>
    </section>
  )
}

function ProjectRows({ p, open, onToggle, files, host }: { p: DProject; open: boolean; onToggle: () => void; files: number; host: string | null }) {
  const sub = "bg-bg/40"
  const extra: Array<[string, DiskSize]> = [
    ["Agent runs' output and logs", p.runs],
    ["Scratch folder and project data", p.other],
  ]
  return (
    <>
      <tr className="cursor-pointer bg-panel/60 hover:bg-raised" onClick={onToggle}>
        <td className="px-3 py-2">
          <span className="flex items-center gap-2">
            <ChevronDown size={13} className={clsx("text-faint transition-transform", !open && "-rotate-90")} />
            <Swatch color={p.color} />
            <span className="font-medium">{p.name}</span>
            {host && <span className="text-[11.5px] text-faint">on {host}</span>}
            <span className="text-[11.5px] text-faint">{plural(p.worktrees.length, "worktree")}</span>
          </span>
        </td>
        <td className="hidden md:table-cell" />
        <td className="px-3 py-2 text-right tabular-nums text-muted">{files.toLocaleString()}</td>
        <td className="px-3 py-2 text-right font-medium tabular-nums">{bytes(p.total)}</td>
      </tr>
      {open && (
        <>
          <tr className={sub} title={p.repoPath}>
            <td className="py-1.5 pr-3 pl-9">
              Repository <span className="ml-1 font-mono text-[11.5px] text-faint">{p.repoPath}</span>
              {p.git && <span className="ml-2 text-[11.5px] text-faint">· {bytes(p.git.bytes)} in .git</span>}
            </td>
            <td className="hidden md:table-cell" />
            <td className="px-3 py-1.5 text-right tabular-nums text-muted">{p.repo ? p.repo.files.toLocaleString() : ""}</td>
            <td className="px-3 py-1.5 text-right tabular-nums">{p.repo ? bytes(p.repo.bytes) : <span className="text-faint italic">Missing</span>}</td>
          </tr>
          {p.worktrees.map((w) => (
            <tr
              key={w.path}
              title={w.path}
              className={clsx(sub, w.taskId && "cursor-pointer hover:bg-raised")}
              onClick={() => w.taskId && navigate({ name: "task", taskId: w.taskId })}
            >
              <td className="py-1.5 pr-3 pl-9">
                {w.taskId ? (
                  <>
                    <span className="mr-2 font-mono text-[11.5px] text-faint">{w.key}</span>
                    {w.title || "Untitled"}
                  </>
                ) : (
                  <span className="font-mono text-[11.5px] text-muted">{baseName(w.path)}</span>
                )}
              </td>
              <td className={clsx("hidden px-3 py-1.5 md:table-cell", reclaimable(w) ? "text-faint italic" : "text-muted")}>{statusLabel(w)}</td>
              <td className="px-3 py-1.5 text-right tabular-nums text-muted">{w.size.files.toLocaleString()}</td>
              <td className="px-3 py-1.5 text-right tabular-nums">{bytes(w.size.bytes)}</td>
            </tr>
          ))}
          {extra
            .filter(([, s]) => s.bytes > 0)
            .map(([label, s]) => (
              <tr key={label} className={sub}>
                <td className="py-1.5 pr-3 pl-9 text-muted">{label}</td>
                <td className="hidden md:table-cell" />
                <td className="px-3 py-1.5 text-right tabular-nums text-muted">{s.files.toLocaleString()}</td>
                <td className="px-3 py-1.5 text-right tabular-nums">{bytes(s.bytes)}</td>
              </tr>
            ))}
        </>
      )}
    </>
  )
}
