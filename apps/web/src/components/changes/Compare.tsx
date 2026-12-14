import { RegistryContext, useAtom, useAtomValue } from "@effect/atom-react"
import { query, STATUSES, taskKey, type HostTask as Task } from "@huntaway/client"
import { TaskId, type DiffResult, type FanoutFacts, type PickOutcome } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit, Schema } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { AlertTriangle, ChevronDown, ChevronRight, Columns3, GitCompareArrows, Loader2, PanelTop, RefreshCw, X } from "lucide-react"
import { useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { useNarrow } from "../../narrow"
import { isShortcut } from "../../shortcuts"
import { useBoard } from "../../state/board"
import { useMutation } from "../../state/mutation"
import { closeCompare, openTask } from "../../state/route"
import { storedBare } from "../../state/storage"
import { harnessLabels, useConfigsOf, useFanout } from "../board/Fanout"
import { WindowControlsSpace } from "../layout/WindowControls"
import { ReviewVerdict } from "../task/Review"
import {
  Button,
  cost,
  duration,
  IconButton,
  Modal,
  ModalFooter,
  PrIcon,
  RESOLUTION_LABELS,
  resultError,
  resultValue,
  RunningDot,
  StatusIcon,
  useClock,
} from "../ui"
import type { Layout } from "./DiffLines"
import { parseDiff, type FileDiff } from "./diffs"
import { BranchView, layoutAtom, LayoutToggle } from "./git/Patches"

type Mode = "side" | "one"
const modeAtom = storedBare<Mode, "side">("ia.compare.mode", Schema.Literals(["side", "one"]), "side")

const statusLabel = (t: Task) =>
  t.status === "done" && t.resolution ? RESOLUTION_LABELS[t.resolution] : (STATUSES.find((s) => s.id === t.status)?.label ?? t.status)
const notDone = (t: Task) => t.status === "done" && t.resolution === "not_done"
const plural = (n: number, what: string) => `${n} ${what}${n === 1 ? "" : "s"}`
const stat = (files: FileDiff[]) => ({ files: files.length, adds: files.reduce((a, f) => a + f.adds, 0), dels: files.reduce((a, f) => a + f.dels, 0) })
const factsQuery = (t: Task) => query("tasks.fanout", t.host_id, { id: t.id })
const byIdOf = (list: ReadonlyArray<FanoutFacts>): Record<string, FanoutFacts> => Object.fromEntries(list.map((x): [string, FanoutFacts] => [x.id, x]))
const siblingsKey = (tasks: ReadonlyArray<Task>) => tasks.map((t) => `${t.host_id}\n${t.id}`).join("\n")
const siblingsOf = (key: string): Array<readonly [string, TaskId]> =>
  (key === "" ? [] : key.split("\n")).flatMap((host, i, a) => (i % 2 === 0 ? [[host, TaskId.make(a[i + 1] ?? "")] as const] : []))
const diffQuery = (host: string, id: TaskId) => query("git.taskDiff", host, { id })

const diffsAtom = Atom.family((key: string) =>
  Atom.readable(
    (get) => siblingsOf(key).map(([host, id]) => [id, get(diffQuery(host, id))] as const),
    (refresh) => {
      for (const [host, id] of siblingsOf(key)) refresh(diffQuery(host, id))
    },
  ),
)

export function CompareView({ taskId }: { taskId: string }) {
  const task = useBoard((s) => s.tasks[taskId])
  const loaded = useBoard((s) => s.loaded)
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented || ref.current?.querySelector("[data-modal]") || document.querySelector("[data-task-modal]")) return
      if (e.target instanceof Element && e.target.closest("input, textarea, [role=combobox], [contenteditable]")) return
      e.preventDefault()
      closeCompare()
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [])
  return (
    <div ref={ref} data-modal data-compare className="fixed inset-0 z-50 flex flex-col bg-bg pt-[env(safe-area-inset-top)]">
      {task?.fanout_id ? (
        <Compare task={task} />
      ) : (
        <>
          <Header title="Compare" />
          <div className="p-6 text-[13px] text-muted">
            {loaded && (task ? "This task wasn't made from one prompt with others." : "This task isn't on the board.")}
          </div>
        </>
      )}
    </div>
  )
}

function Header({ title, children }: { title: ReactNode; children?: ReactNode }) {
  return (
    <div className="drag flex shrink-0 items-center gap-2 border-b border-line px-4 py-2 narrow:px-2">
      <WindowControlsSpace side="left" className="-my-2 -ml-4" />
      <GitCompareArrows size={15} className="shrink-0 text-accent" />
      <div className="min-w-0 flex-1 truncate text-[13.5px] font-semibold">{title}</div>
      {children}
      <IconButton title="Close (Esc)" aria-label="Close" onClick={closeCompare}>
        <X size={16} />
      </IconButton>
      <WindowControlsSpace side="right" className="-my-2 -mr-4" />
    </div>
  )
}

function Compare({ task }: { task: Task }) {
  const tasks = useFanout(task)
  const labels = harnessLabels(tasks, useConfigsOf(tasks))
  const narrow = useNarrow()
  const [modeChoice, setMode] = useAtom(modeAtom)
  const mode: Mode = narrow ? "one" : modeChoice
  const [layout, setLayout] = useAtom(layoutAtom)
  const factsRes = useAtomValue(factsQuery(task))
  const error = resultError(factsRes)
  const factsList = error === null ? resultValue(factsRes) : undefined
  const facts = useMemo(
    () => (factsList ? { byId: byIdOf(factsList), at: AsyncResult.isSuccess(factsRes) ? factsRes.timestamp : 0 } : null),
    [factsList, factsRes],
  )
  const diffsOf = diffsAtom(siblingsKey(tasks))
  const diffResults = useAtomValue(diffsOf)
  const diffs = useMemo(() => {
    const out: Record<string, DiffResult> = {}
    for (const [id, result] of diffResults) {
      const err = resultError(result)
      const val = resultValue(result)
      if (err !== null) out[id] = { available: false, reason: err }
      else if (val) out[id] = val
    }
    return out
  }, [diffResults])
  const registry = useContext(RegistryContext)
  const [picking, setPicking] = useState<Task | null>(null)
  const files = useMemo(() => Object.fromEntries(Object.entries(diffs).map(([id, d]) => [id, d.available ? parseDiff(d.patch ?? "") : []])), [diffs])
  const [shownId, setShown] = useState<string>(task.id)
  const shown = tasks.find((t) => t.id === shownId) ?? tasks[0] ?? task
  const labelOf = (t: Task) => labels[tasks.indexOf(t)] ?? ""

  const move = useCallback((by: number) => setShown((id) => tasks[(tasks.findIndex((t) => t.id === id) + by + tasks.length) % tasks.length]?.id ?? id), [tasks])
  useEffect(() => {
    if (mode !== "one") return undefined
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey || document.querySelector("[data-compare] [data-modal], [data-task-modal]")) return
      if (e.target instanceof Element && e.target.closest("input, textarea, [role=combobox], [contenteditable]")) return
      const numbered = /^[1-9]$/.test(e.key) ? tasks[Number(e.key) - 1] : undefined
      if (e.key === "ArrowRight" || isShortcut(e, "compare.next")) move(1)
      else if (e.key === "ArrowLeft" || isShortcut(e, "compare.previous")) move(-1)
      else if (numbered) setShown(numbered.id)
      else return
      e.preventDefault()
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [mode, move, tasks])

  const body = useRef<HTMLDivElement>(null)
  const goTo = useRef<{ id: string; path: string } | null>(null)
  const [goTick, setGoTick] = useState(0)
  const openFile = (id: string, path: string) => {
    if (mode === "one") setShown(id)
    goTo.current = { id, path }
    setGoTick((n) => n + 1)
  }
  useEffect(() => {
    const to = goTo.current
    if (!to || goTick === 0 || shownId === "") return
    goTo.current = null
    body.current?.querySelector(`[data-sibling="${CSS.escape(to.id)}"] [data-file="${CSS.escape(to.path)}"]`)?.scrollIntoView({ block: "start" })
  }, [goTick, shownId])

  const running = tasks.some((t) => t.running)
  const summary = (t: Task, wide?: boolean) => (
    <Summary
      t={t}
      label={labelOf(t)}
      facts={facts?.byId[t.id]}
      factsAt={facts?.at ?? 0}
      ticking={running}
      diff={diffs[t.id]}
      files={files[t.id]}
      picked={!notDone(t) && tasks.every((o) => o === t || notDone(o))}
      onPick={() => {
        registry.refresh(factsQuery(t))
        setPicking(t)
      }}
      wide={wide}
    />
  )
  const diffOf = (t: Task, l: Layout) => (
    <div data-sibling={t.id} className="min-w-0 bg-bg p-2 font-mono text-[12px] leading-[18px]">
      {diffs[t.id] ? (
        <BranchView diff={diffs[t.id] ?? null} layout={l} />
      ) : (
        <div className="flex items-center gap-2 px-1.5 font-sans text-faint">
          <Loader2 size={12} className="animate-spin" /> Loading the diff…
        </div>
      )}
    </div>
  )

  return (
    <>
      <Header
        title={
          <>
            Compare {tasks.length} tasks from one prompt <span className="font-normal text-muted narrow:hidden">· {task.title}</span>
          </>
        }
      >
        {!narrow && (
          <div className="flex shrink-0 rounded-md border border-line p-0.5 text-[12px]" role="group" aria-label="How to show them">
            {(
              [
                ["side", "Side by side", Columns3],
                ["one", "One at a time", PanelTop],
              ] as const
            ).map(([m, label, Icon]) => (
              <button
                key={m}
                aria-pressed={mode === m}
                onClick={() => setMode(m)}
                className={clsx("flex items-center gap-1.5 rounded px-2 py-0.5", mode === m ? "bg-white/10 text-fg" : "text-muted hover:text-fg")}
              >
                <Icon size={13} /> {label}
              </button>
            ))}
          </div>
        )}
        {mode === "one" && !narrow && (
          <span className="shrink-0 font-mono text-[11.5px]">
            <LayoutToggle layout={layout} onToggle={() => setLayout(layout === "split" ? "unified" : "split")} />
          </span>
        )}
        <IconButton
          title="Load the diffs again"
          aria-label="Load the diffs again"
          onClick={() => {
            registry.refresh(factsQuery(task))
            registry.refresh(diffsOf)
          }}
        >
          <RefreshCw size={14} />
        </IconButton>
      </Header>
      {error && <div className="shrink-0 border-b border-line bg-red-500/10 px-4 py-1.5 text-[12px] text-red-300">{error}</div>}
      {tasks.length < 2 ? (
        <div className="p-6 text-[13px] text-muted">The other tasks made from this prompt aren&apos;t on the board any more.</div>
      ) : mode === "side" ? (
        <div ref={body} className="flex min-h-0 flex-1 flex-col">
          <FilesOverview tasks={tasks} files={files} onOpen={openFile} />
          <div className="flex min-h-0 flex-1 overflow-x-auto">
            {tasks.map((t) => (
              <section key={t.id} aria-label={taskKey(t)} className="flex min-w-[420px] flex-1 basis-0 flex-col border-r border-line last:border-r-0">
                <div className="max-h-[45%] shrink-0 overflow-y-auto border-b border-line">{summary(t)}</div>
                <div className="min-h-0 flex-1 overflow-auto">{diffOf(t, "unified")}</div>
              </section>
            ))}
          </div>
        </div>
      ) : (
        <div ref={body} className="flex min-h-0 flex-1 flex-col narrow:overflow-y-auto">
          <div role="tablist" aria-label="Tasks" className="flex shrink-0 gap-1.5 overflow-x-auto border-b border-line px-3 py-2 [scrollbar-width:none]">
            {tasks.map((t, i) => {
              const s = stat(files[t.id] ?? [])
              return (
                <button
                  key={t.id}
                  role="tab"
                  aria-selected={t.id === shown.id}
                  title={`${taskKey(t)} · ${labelOf(t)}${i < 9 ? ` (${i + 1})` : ""}`}
                  onClick={() => setShown(t.id)}
                  className={clsx(
                    "flex h-8 shrink-0 items-center gap-1.5 rounded-full border px-3 text-[12.5px] narrow:h-9",
                    t.id === shown.id ? "border-accent/50 bg-accent/10 text-fg" : "border-line text-muted hover:text-fg",
                  )}
                >
                  <StatusIcon status={t.status} size={12} />
                  <span className="font-mono text-[11px] text-faint">{taskKey(t)}</span>
                  {labelOf(t)}
                  {t.running && <RunningDot />}
                  {diffs[t.id]?.available && (
                    <span className="text-[11px]">
                      <span className="text-emerald-400">+{s.adds}</span> <span className="text-red-400">−{s.dels}</span>
                    </span>
                  )}
                </button>
              )
            })}
            {!narrow && <span className="ml-auto shrink-0 self-center text-[11px] text-faint">← → to switch</span>}
          </div>
          {!narrow && <FilesOverview tasks={tasks} files={files} onOpen={openFile} current={shown.id} />}
          <div className="flex min-h-0 flex-1 narrow:flex-none narrow:flex-col">
            <div className="w-[340px] shrink-0 overflow-y-auto border-r border-line narrow:w-auto narrow:border-r-0 narrow:border-b">
              {summary(shown, true)}
            </div>
            <div className="min-h-0 min-w-0 flex-1 overflow-auto narrow:flex-none narrow:overflow-y-hidden">{diffOf(shown, narrow ? "unified" : layout)}</div>
          </div>
        </div>
      )}
      {picking && <PickDialog picked={picking} others={tasks.filter((t) => t.id !== picking.id)} labelOf={labelOf} onClose={() => setPicking(null)} />}
    </>
  )
}

function Summary({
  t,
  label,
  facts,
  factsAt,
  ticking,
  diff,
  files,
  picked,
  onPick,
  wide,
}: {
  t: Task
  label: string
  facts: FanoutFacts | undefined
  factsAt: number
  ticking: boolean
  diff: DiffResult | undefined
  files: FileDiff[] | undefined
  picked: boolean
  onPick: () => void
  wide?: boolean | undefined
}) {
  const key = taskKey(t)
  const now = useClock(ticking ? 1000 : 3_600_000)
  const secs = facts ? facts.run_secs + (t.running ? Math.max(0, now - factsAt) / 1000 : 0) : null
  const s = stat(files ?? [])
  const commits = diff?.commits?.trim() ? diff.commits.trim().split("\n").length : 0
  return (
    <div className="space-y-2.5 p-3 text-[12.5px]">
      <div className="flex items-center gap-2">
        <StatusIcon status={t.status} />
        <span className="shrink-0 font-mono text-[11.5px] text-faint">{key}</span>
        <span className="min-w-0 truncate text-[13.5px] font-semibold text-fg" title={label}>
          {label}
        </span>
        {t.running && <RunningDot />}
        {picked && <span className="shrink-0 rounded-full bg-emerald-500/15 px-2 text-[11px] text-emerald-300">Picked</span>}
      </div>
      <dl className={clsx("grid gap-x-3 gap-y-1", wide ? "grid-cols-[auto_1fr]" : "grid-cols-[auto_1fr_auto_1fr]")}>
        <Fact label="Status">{statusLabel(t)}</Fact>
        <Fact label="Cost">{cost(t.cost_usd) ?? "—"}</Fact>
        <Fact label="Agent time">
          {secs === null ? (
            "…"
          ) : (
            <span title={facts ? `${plural(facts.runs, "run")}, all together` : undefined}>
              {secs >= 1 ? duration(secs * 1000) : secs > 0 ? "<1s" : "—"}
              {facts && facts.runs > 1 && <span className="text-faint"> · {plural(facts.runs, "run")}</span>}
            </span>
          )}
        </Fact>
        <Fact label="Changes">
          {!diff ? (
            "…"
          ) : !diff.available ? (
            <span className="text-faint">none to show</span>
          ) : (
            <span>
              {plural(s.files, "file")} <span className="text-emerald-400">+{s.adds}</span> <span className="text-red-400">−{s.dels}</span>
              {commits > 0 && <span className="text-faint"> · {plural(commits, "commit")}</span>}
            </span>
          )}
        </Fact>
        {facts && facts.uncommitted_count > 0 && (
          <Fact label="Uncommitted">
            <span className="text-amber-300" title={facts.uncommitted.join("\n")}>
              {plural(facts.uncommitted_count, "file")}
            </span>
          </Fact>
        )}
        {t.pr_url && (
          <Fact label="Pull request">
            <PrIcon url={t.pr_url} label />
          </Fact>
        )}
      </dl>
      <div>
        <div className="mb-1 text-[11px] font-medium tracking-wide text-faint uppercase">Review</div>
        <ReviewVerdict task={t} />
      </div>
      <div className="flex flex-wrap gap-2 pt-0.5">
        <Button size="sm" variant="ghost" onClick={() => openTask(t.id)}>
          Open
        </Button>
        {!notDone(t) && (
          <Button size="sm" variant="primary" onClick={onPick} title={`Keep ${key}, and complete the others as Not done`}>
            Pick this one
          </Button>
        )}
      </div>
    </div>
  )
}

const Fact = ({ label, children }: { label: string; children: ReactNode }) => (
  <>
    <dt className="text-faint">{label}</dt>
    <dd className="min-w-0 truncate text-fg">{children}</dd>
  </>
)

function FilesOverview({
  tasks,
  files,
  onOpen,
  current,
}: {
  tasks: Task[]
  files: Record<string, FileDiff[]>
  onOpen: (id: string, path: string) => void
  current?: string | undefined
}) {
  const paths = useMemo(() => [...new Set(tasks.flatMap((t) => (files[t.id] ?? []).map((f) => f.path)))].toSorted(), [tasks, files])
  const [open, setOpen] = useState<boolean | null>(null)
  if (!paths.length) return null
  const isOpen = open ?? paths.length <= 12
  return (
    <div className="shrink-0 border-b border-line">
      <button onClick={() => setOpen(!isOpen)} className="flex w-full items-center gap-1.5 px-4 py-1.5 text-left text-[12px] text-muted hover:text-fg">
        {isOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
        {plural(paths.length, "file")} changed between them
      </button>
      {isOpen && (
        <div className="max-h-48 overflow-auto px-4 pb-2">
          <table className="font-mono text-[11.5px]">
            <thead>
              <tr className="text-left text-faint">
                <th className="pr-4 font-normal">File</th>
                {tasks.map((t) => (
                  <th key={t.id} className={clsx("px-2 font-normal", t.id === current && "text-fg")}>
                    {taskKey(t)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {paths.map((p) => (
                <tr key={p} className="hover:bg-white/[0.03]">
                  <td className="max-w-[40vw] truncate pr-4 text-muted" title={p}>
                    {p}
                  </td>
                  {tasks.map((t) => {
                    const f = files[t.id]?.find((x) => x.path === p)
                    return (
                      <td key={t.id} className="px-2 whitespace-nowrap">
                        {f ? (
                          <button className="hover:underline" title={`${taskKey(t)}: go to its diff of ${p}`} onClick={() => onOpen(t.id, p)}>
                            <span className="text-emerald-400">+{f.adds}</span> <span className="text-red-400">−{f.dels}</span>
                          </button>
                        ) : (
                          <span className="text-faint">·</span>
                        )}
                      </td>
                    )
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  )
}

function PickDialog({ picked, others, labelOf, onClose }: { picked: Task; others: Task[]; labelOf: (t: Task) => string; onClose: () => void }) {
  const read = useAtomValue(factsQuery(picked))
  const loadErr = resultError(read)
  const fresh = AsyncResult.isSuccess(read) && !read.waiting ? read.value : undefined
  const facts = useMemo(() => (fresh ? byIdOf(fresh) : null), [fresh])
  const [discard, setDiscard] = useState(false)
  const [deleteBranches, setDeleteBranches] = useState(false)
  const [closePrs, setClosePrs] = useState(false)
  const [{ busy, error: err }, pickFanout] = useMutation("tasks.pickFanout")
  const [results, setResults] = useState<ReadonlyArray<PickOutcome> | null>(null)
  const f = (t: Task) => facts?.[t.id]
  const dirty = others.filter((t) => (f(t)?.uncommitted_count ?? 0) > 0)
  const branches = others.filter((t) => f(t)?.branch)
  const prs = others.filter((t) => t.pr_url)
  const pick = () => {
    if (busy || !facts) return
    void pickFanout(picked.host_id, { id: picked.id, pick: { delete_branches: deleteBranches, close_prs: closePrs, discard_uncommitted: discard } }).then(
      (exit) => {
        if (!Exit.isSuccess(exit)) return
        if (exit.value.results.some((o) => o.notes.length)) setResults(exit.value.results)
        else onClose()
      },
    )
  }
  const name = `${taskKey(picked)} (${labelOf(picked)})`
  if (results)
    return (
      <Modal title={`Picked ${name}`} onClose={onClose} width="max-w-lg">
        <div className="space-y-3 text-[13px]">
          {results.map((o) => (
            <div key={o.id} className="space-y-1">
              <div className="text-fg">
                <span className="font-mono text-[12px] text-faint">{o.key}</span> {outcomeText(o)}
              </div>
              {o.notes.map((n) => (
                <div key={n} className="flex gap-1.5 text-[12px] whitespace-pre-wrap text-amber-300">
                  <AlertTriangle size={12} className="mt-0.5 shrink-0" /> {n}
                </div>
              ))}
            </div>
          ))}
          <ModalFooter className="flex justify-end">
            <Button variant="primary" onClick={onClose}>
              Done
            </Button>
          </ModalFooter>
        </div>
      </Modal>
    )
  return (
    <Modal title={`Pick ${name}?`} onClose={onClose} onSubmit={pick} width="max-w-lg">
      <div className="space-y-4 text-[13px]">
        <p className="text-muted">
          {taskKey(picked)} stays as it is. {others.length === 1 ? "The other one is" : `The other ${others.length} are`} completed as{" "}
          <span className="text-fg">Not done</span>, and {others.length === 1 ? "its worktree is" : "their worktrees are"} removed:
        </p>
        {!facts && !loadErr && (
          <div className="flex items-center gap-2 text-faint">
            <Loader2 size={13} className="animate-spin" /> Checking their worktrees…
          </div>
        )}
        {loadErr && <div className="rounded bg-red-500/10 p-2 text-[12px] text-red-300">Couldn&apos;t check their worktrees: {loadErr}</div>}
        {facts && (
          <ul className="space-y-2">
            {others.map((t) => {
              const x = f(t)
              const notes: Array<readonly [string, ReactNode]> = [
                ...(x?.working || t.running
                  ? ([
                      [
                        "working",
                        <span key="w" className="text-amber-300">
                          Its agent is at work: it&apos;s stopped.
                        </span>,
                      ],
                    ] as const)
                  : []),
                ...(t.status === "done" ? ([["done", `Done already (${statusLabel(t)}): it stays so, and is cleaned up.`]] as const) : []),
                ...(x && x.uncommitted_count > 0
                  ? ([
                      [
                        "uncommitted",
                        <span key="u" className="text-amber-300" title={x.uncommitted.join("\n")}>
                          {plural(x.uncommitted_count, "uncommitted change")} in its worktree:{" "}
                          {x.uncommitted
                            .slice(0, 3)
                            .map((l) => l.slice(3))
                            .join(", ")}
                          {x.uncommitted_count > 3 && "…"}
                        </span>,
                      ],
                    ] as const)
                  : []),
                ...(x?.stray_commits
                  ? ([
                      [
                        "stray",
                        <span key="s" className="text-amber-300">
                          {plural(x.stray_commits, "commit")} in its worktree on no branch (a detached HEAD): its worktree is kept, so they aren&apos;t lost.
                        </span>,
                      ],
                    ] as const)
                  : []),
                ...(x?.uncommitted_error
                  ? ([
                      [
                        "unchecked",
                        <span key="e" className="text-amber-300">
                          Its worktree couldn&apos;t be checked: {x.uncommitted_error}
                        </span>,
                      ],
                    ] as const)
                  : []),
                ...(!t.worktree_path ? ([["no-worktree", "It has no worktree."]] as const) : []),
              ]
              return (
                <li key={t.id} className="rounded-lg border border-line px-3 py-2">
                  <div className="flex items-center gap-2">
                    <StatusIcon status={t.status} size={13} />
                    <span className="font-mono text-[12px] text-faint">{taskKey(t)}</span>
                    <span className="min-w-0 truncate text-fg">{labelOf(t)}</span>
                  </div>
                  {notes.length > 0 && (
                    <ul className="mt-1 space-y-0.5 text-[12px] text-muted">
                      {notes.map(([k, n]) => (
                        <li key={k}>{n}</li>
                      ))}
                    </ul>
                  )}
                </li>
              )
            })}
          </ul>
        )}
        {facts && (
          <div className="space-y-2.5">
            {dirty.length > 0 && (
              <Check checked={discard} onChange={setDiscard} danger label="Discard their uncommitted changes">
                {discard
                  ? `The uncommitted changes in ${dirty.map(taskKey).join(", ")} are lost.`
                  : `Unticked, ${dirty.map(taskKey).join(", ")} ${dirty.length === 1 ? "keeps its worktree" : "keep their worktrees"} with the changes in, to look at later.`}
              </Check>
            )}
            {branches.length > 0 && (
              <Check checked={deleteBranches} onChange={setDeleteBranches} danger label={branches.length === 1 ? "Delete its branch" : "Delete their branches"}>
                {branches.map((t) => f(t)?.branch ?? "").join(", ")}
                {branches.some((t) => f(t)?.pushed) && ", here and where they're pushed"}. Commits on them that aren&apos;t merged anywhere are lost. A branch
                is kept while its worktree is, while a pull request kept open has it, or if its pushed copy can&apos;t be deleted: picking again deletes it.
              </Check>
            )}
            {prs.length > 0 && (
              <Check checked={closePrs} onChange={setClosePrs} label={prs.length === 1 ? "Close its pull request" : "Close their pull requests"}>
                {prs.map((t) => `${taskKey(t)}: ${t.pr_url}`).join(", ")}
              </Check>
            )}
          </div>
        )}
        {err && <div className="rounded bg-red-500/10 p-2 text-[12px] whitespace-pre-wrap text-red-300">{err}</div>}
        <ModalFooter className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" disabled={busy || !facts} onClick={pick}>
            {busy && <Loader2 size={13} className="animate-spin" />} Pick {taskKey(picked)}
          </Button>
        </ModalFooter>
      </div>
    </Modal>
  )
}

function Check({
  checked,
  onChange,
  label,
  danger,
  children,
}: {
  checked: boolean
  onChange: (v: boolean) => void
  label: string
  danger?: boolean
  children: ReactNode
}) {
  return (
    <label className="flex cursor-pointer gap-2.5">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
        className={clsx("mt-0.5 shrink-0", danger ? "accent-red-500" : "accent-accent")}
      />
      <span>
        <span className="text-fg">{label}</span>
        <span className="block text-[12px] text-muted">{children}</span>
      </span>
    </label>
  )
}

function outcomeText(o: PickOutcome) {
  return [
    o.completed ? "completed as Not done" : o.stopped ? "stopped" : "left as it was",
    o.worktree !== "none" && `worktree ${o.worktree}`,
    o.branch !== "none" && `branch ${o.branch}`,
    o.pushed_branch !== "none" && `pushed branch ${o.pushed_branch}`,
    o.pr !== "none" && `pull request ${o.pr === "closed" ? "closed" : "kept open"}`,
  ]
    .filter(Boolean)
    .join(" · ")
}
