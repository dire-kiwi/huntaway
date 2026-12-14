import { clsx } from "clsx"
import { ChevronDown } from "lucide-react"
import { Fragment, useState, type ReactNode } from "react"
import { nowMillis } from "../../../state/clock"
import { navigate } from "../../../state/route"
import { localeDateString, localeString, localeTimeString } from "../../ui/dates"
import { DailyBarChart, EmptyBox, StatTile, Swatch, useTip } from "../chart"
import {
  addDays,
  atHour,
  dayKey,
  hm,
  HOUR,
  mergeSpans,
  NEUTRAL,
  partsOf,
  SCRATCH,
  splitByDay,
  type Activity,
  type AEvent,
  type AProject,
  type ATask,
  type RunSpan,
  type Span,
  type TaskTotals,
} from "./analytics"
import type { View } from "./useActivity"

export const projectOf = (a: Activity, taskId: string): AProject =>
  a.projects[a.tasks[taskId]?.projectId ?? SCRATCH] ?? a.projects[SCRATCH] ?? { id: SCRATCH, name: "No project", key: "No project", color: NEUTRAL }
export const colorOf = (a: Activity, taskId: string) => projectOf(a, taskId).color
export const hourLabel = (day: number, h: number) => localeTimeString(atHour(day, h), { hour: "numeric" }, [])
export const numbered = <T,>(list: ReadonlyArray<T>) => list.map((value, n) => ({ n, value }))
export const todayKey = () => dayKey(nowMillis())
export const clock = (t: number) => localeTimeString(t, { hour: "numeric", minute: "2-digit" }, [])
const openTask = (t: ATask | undefined) => t && navigate({ name: "task", taskId: t.id })
const EVENT_LABEL: Record<AEvent["kind"], string> = { prompt: "", start: "Started the task", merge: "Moved to Ready for merge" }

export function lanes<T extends Span>(spans: T[]): T[][] {
  const out: T[][] = []
  for (const s of spans.toSorted((x, y) => x.start - y.start)) {
    const lane = out.find((l) => (l.at(-1)?.end ?? 0) <= s.start)
    if (lane) lane.push(s)
    else out.push([s])
  }
  return out
}

export function SpanTip({ a, s, label }: { a: Activity; s: Span; label: string }) {
  const t = a.tasks[s.taskId]
  const p = projectOf(a, s.taskId)
  return (
    <>
      <div className="flex items-center gap-1.5">
        <Swatch color={p.color} />
        <span className="font-mono text-[11.5px] text-muted">{t?.key ?? "Deleted"}</span>
      </div>
      {t && t.kind !== "scratch" && <div className="mt-0.5 text-fg">{t.title}</div>}
      <div className="mt-1 text-muted tabular-nums">
        {label} · {clock(s.start)}–{clock(s.end)} · {hm(s.end - s.start)}
      </div>
    </>
  )
}

export function Legend({ projects, children }: { projects: AProject[]; children?: ReactNode }) {
  return (
    <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11.5px] text-muted">
      {projects.map((p) => (
        <span key={p.id} className="flex items-center gap-1.5">
          <Swatch color={p.color} /> {p.name}
        </span>
      ))}
      {children}
    </div>
  )
}

export function DayTimeline({ view, day }: { view: View; day: number }) {
  const { bind, node } = useTip()
  const a = view.data
  const end = addDays(day, 1)
  const clipTo = <T extends Span>(s: T): T | null => {
    const [start, e] = [Math.max(s.start, day), Math.min(s.end, end)]
    return e > start ? { ...s, start, end: e } : null
  }
  const mine = mergeSpans(view.spans)
    .map(clipTo)
    .filter((s): s is Span => !!s)
  const runs = view.runs.map(clipTo).filter((s): s is RunSpan => !!s)
  const events = view.events.filter((e) => e.at >= day && e.at < end)
  const runLanes = lanes(runs).slice(0, 6)
  if (!mine.length && !runs.length) return <EmptyBox>No activity on this day</EmptyBox>

  const times = [...mine.flatMap((s) => [s.start, s.end]), ...runs.flatMap((s) => [s.start, s.end])]
  const firstH = Math.max(0, Math.floor((Math.min(...times) - day) / HOUR) - 1)
  const lastH = Math.min(24, Math.ceil((Math.max(...times) - day) / HOUR) + 1)
  const span = Math.max(lastH - firstH, 6)
  const startH = Math.max(0, Math.min(firstH, 24 - span))
  const x = (t: number) => `${(((t - day) / HOUR - startH) * 100) / span}%`
  const w = (s: Span) => `max(2px, calc(${((s.end - s.start) / HOUR / span) * 100}% - 1px))`
  const hoursShown: number[] = []
  for (let h = startH; h <= startH + span; h += span > 12 ? 2 : 1) hoursShown.push(h)
  const lines = hoursShown.map((h) => (
    <div key={h} className="pointer-events-none absolute -top-1 -bottom-1 border-l border-white/[0.05]" style={{ left: `${((h - startH) * 100) / span}%` }} />
  ))
  const shownProjects = Object.values(a.projects).filter((p) => [...mine, ...runs].some((s) => projectOf(a, s.taskId).id === p.id))

  return (
    <div className="rounded-lg border border-line bg-panel/60 p-4">
      <div className="grid grid-cols-[64px_1fr] gap-y-2">
        <div />
        <div className="relative h-4">
          {hoursShown.map((h) => (
            <span
              key={h}
              className="absolute -translate-x-1/2 text-[10.5px] whitespace-nowrap text-faint tabular-nums"
              style={{ left: `${((h - startH) * 100) / span}%` }}
            >
              {hourLabel(day, h)}
            </span>
          ))}
        </div>
        <div className="pt-1 text-[11.5px] text-muted">You</div>
        <div className="relative h-7">
          {lines}
          {mine.map((s) => (
            <div
              key={s.start}
              className="absolute top-0 h-5 rounded-[4px]"
              style={{ left: x(s.start), width: w(s), background: colorOf(a, s.taskId) }}
              {...bind(() => <SpanTip a={a} s={s} label="Prompting" />)}
            />
          ))}
          {events.map((e) => (
            <div
              key={`${e.taskId}-${e.at}-${e.kind}`}
              className="absolute top-5 h-2 w-[2px] -translate-x-1/2 rounded-full bg-fg/70"
              style={{ left: x(e.at) }}
              {...bind(() => (
                <>
                  <div className="text-muted tabular-nums">
                    {clock(e.at)} · <span className="font-mono">{a.tasks[e.taskId]?.key}</span>
                  </div>
                  <div className="mt-0.5 line-clamp-4">{e.kind === "prompt" ? e.text : EVENT_LABEL[e.kind]}</div>
                </>
              ))}
            />
          ))}
        </div>
        <div className="pt-0.5 text-[11.5px] text-muted">Agents</div>
        <div className="relative space-y-[2px]">
          {lines}
          {runLanes.length === 0 && <div className="h-3" />}
          {numbered(runLanes).map(({ n, value: lane }) => (
            <div key={n} className="relative h-3">
              {lane.map((s) => (
                <div
                  key={s.start}
                  className="absolute top-0 h-3 rounded-[3px] opacity-60"
                  style={{ left: x(s.start), width: w(s), background: colorOf(a, s.taskId) }}
                  {...bind(() => <SpanTip a={a} s={s} label={s.running ? "Agent running" : "Agent ran"} />)}
                />
              ))}
            </div>
          ))}
        </div>
      </div>
      <Legend projects={shownProjects}>
        <span className="text-faint">Ticks mark prompts</span>
      </Legend>
      {node}
    </div>
  )
}

export function Report({ view }: { view: View }) {
  const days = Math.round((view.data.to - view.data.from) / (24 * HOUR))
  const active = view.spans.reduce((n, s) => n + s.end - s.start, 0)
  const agent = view.runs.reduce((n, s) => n + s.end - s.start, 0)
  const tasks = [...view.totals.values()].filter((t) => t.prompts > 0 || t.active > 0).length
  const activeDays = new Set(view.spans.flatMap(splitByDay).map((s) => dayKey(s.start))).size
  return (
    <>
      <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
        <StatTile label="Active time" value={hm(active)} hint={activeDays ? `over ${activeDays} day${activeDays === 1 ? "" : "s"}` : "no activity"} hero />
        <StatTile label="Prompts" value={String(view.events.length)} hint={`${view.events.filter((e) => e.kind === "prompt").length} typed`} />
        <StatTile label="Tasks" value={String(tasks)} hint="prompted or worked on" />
        <StatTile label="Agent time" value={hm(agent)} hint={`${view.runs.length} run${view.runs.length === 1 ? "" : "s"}`} />
      </div>
      <section>
        <h2 className="mb-2 text-[13px] font-medium">{days <= 1 ? "Timeline" : "Active time per day"}</h2>
        {days <= 1 ? <DayTimeline view={view} day={view.data.from} /> : <DailyChart view={view} />}
      </section>
      <TaskTable view={view} />
      <PromptLog events={view.events} a={view.data} />
    </>
  )
}

function DailyChart({ view }: { view: View }) {
  const a = view.data
  const days: number[] = []
  for (let d = a.from; d < a.to; d = addDays(d, 1)) days.push(d)
  const order = Object.values(a.projects)
  const perDay = new Map<string, Map<string, number>>()
  for (const s of view.spans.flatMap(splitByDay)) {
    const k = dayKey(s.start)
    const pid = projectOf(a, s.taskId).id
    const m = perDay.get(k) ?? new Map<string, number>()
    m.set(pid, (m.get(pid) ?? 0) + s.end - s.start)
    perDay.set(k, m)
  }
  const totals = days.map((d) => [...(perDay.get(dayKey(d))?.values() ?? [])].reduce((x, y) => x + y, 0))
  const maxH = Math.max(Math.max(0, ...totals) / HOUR, 1)
  const step = [0.5, 1, 2, 3, 4, 6, 8, 12].find((s) => maxH / s <= 4) ?? 12
  const topH = Math.ceil(maxH / step) * step
  const top = topH * HOUR
  const ticks: { pct: number; label: string }[] = []
  for (let h = 0; h <= topH + 1e-9; h += step) ticks.push({ pct: (h * HOUR * 100) / top, label: `${h}h` })
  const shown = order.filter((p) => days.some((d) => perDay.get(dayKey(d))?.has(p.id)))
  const today = todayKey()
  const segsOf = (d: number) => {
    const m = perDay.get(dayKey(d))
    return order.filter((p) => m?.has(p.id)).map((p) => ({ p, ms: m?.get(p.id) ?? 0 }))
  }
  return (
    <DailyBarChart
      pad="pl-9"
      gap
      days={days}
      items={days}
      ticks={ticks}
      dayNum={(d) => partsOf(d).day}
      isToday={(d) => dayKey(d) === today}
      renderBar={(d) => {
        const segs = segsOf(d)
        return segs.map(({ p, ms }, j) => (
          <div
            key={p.id}
            className={clsx("w-full shrink-0", j === segs.length - 1 && "rounded-t-[4px]")}
            style={{ height: `calc(${(ms * 100) / top}% - 2px)`, minHeight: 2, background: p.color }}
          />
        ))
      }}
      renderTip={(d, i) => {
        const segs = segsOf(d)
        return (
          <>
            <div className="mb-1 font-medium">{localeDateString(d, { weekday: "short", day: "numeric", month: "short" })}</div>
            {segs.length === 0 && <div className="text-faint">No activity</div>}
            {segs.map(({ p, ms }) => (
              <div key={p.id} className="flex items-center gap-1.5">
                <Swatch color={p.color} />
                <span className="min-w-0 flex-1 truncate text-muted">{p.name}</span>
                <span className="pl-3 tabular-nums">{hm(ms)}</span>
              </div>
            ))}
            {segs.length > 1 && <div className="mt-1 border-t border-line pt-1 text-right tabular-nums">{hm(totals[i] ?? 0)}</div>}
          </>
        )
      }}
      footer={shown.length > 0 ? <Legend projects={shown} /> : undefined}
    />
  )
}

const when = (t: number | null) => (t === null ? "" : localeString(t, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" }))

export function TaskTable({ view }: { view: View }) {
  const a = view.data
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({})
  const groups = new Map<string, { project: AProject; rows: TaskTotals[]; active: number; agent: number; prompts: number }>()
  for (const t of view.totals.values()) {
    const p = projectOf(a, t.taskId)
    const g = groups.get(p.id) ?? { project: p, rows: [], active: 0, agent: 0, prompts: 0 }
    g.rows.push(t)
    g.active += t.active
    g.agent += t.agent
    g.prompts += t.prompts
    groups.set(p.id, g)
  }
  const sorted = [...groups.values()].toSorted((x, y) => y.active - x.active || y.agent - x.agent)
  const total = sorted.reduce((n, g) => ({ active: n.active + g.active, agent: n.agent + g.agent, prompts: n.prompts + g.prompts }), {
    active: 0,
    agent: 0,
    prompts: 0,
  })
  return (
    <section>
      <h2 className="mb-2 text-[13px] font-medium">By project and task</h2>
      {sorted.length === 0 ? (
        <EmptyBox>No prompts or agent runs in this range</EmptyBox>
      ) : (
        <div className="overflow-hidden rounded-lg border border-line">
          <table className="w-full text-[12.5px]">
            <thead className="bg-panel text-left text-[11.5px] text-faint">
              <tr>
                <th className="px-3 py-2 font-normal">Task</th>
                <th className="w-20 px-3 py-2 text-right font-normal">Prompts</th>
                <th className="w-24 px-3 py-2 text-right font-normal">Active</th>
                <th className="w-24 px-3 py-2 text-right font-normal">Agent</th>
                <th className="hidden w-36 px-3 py-2 font-normal lg:table-cell">First prompt</th>
                <th className="hidden w-36 px-3 py-2 font-normal lg:table-cell">Last prompt</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line">
              {sorted.map((g) => (
                <Fragment key={g.project.id}>
                  <tr
                    className="cursor-pointer bg-panel/60 hover:bg-raised"
                    onClick={() => setCollapsed({ ...collapsed, [g.project.id]: !collapsed[g.project.id] })}
                  >
                    <td className="px-3 py-2">
                      <span className="flex items-center gap-2">
                        <ChevronDown size={13} className={clsx("text-faint transition-transform", collapsed[g.project.id] && "-rotate-90")} />
                        <Swatch color={g.project.color} />
                        <span className="font-medium">{g.project.name}</span>
                        <span className="text-[11.5px] text-faint">
                          {g.rows.length} {g.rows.length === 1 ? "thread" : "threads"}
                        </span>
                      </span>
                    </td>
                    <td className="px-3 py-2 text-right tabular-nums">{g.prompts}</td>
                    <td className="px-3 py-2 text-right font-medium tabular-nums">{hm(g.active)}</td>
                    <td className="px-3 py-2 text-right tabular-nums text-muted">{hm(g.agent)}</td>
                    <td className="hidden lg:table-cell" colSpan={2} />
                  </tr>
                  {!collapsed[g.project.id] &&
                    g.rows
                      .toSorted((x, y) => y.active - x.active || y.agent - x.agent)
                      .map((r) => {
                        const t = a.tasks[r.taskId]
                        return (
                          <tr key={r.taskId} className={clsx("bg-bg/40", t && "cursor-pointer hover:bg-raised")} onClick={() => openTask(t)}>
                            <td className="py-1.5 pr-3 pl-9">
                              <span className="mr-2 font-mono text-[11.5px] text-faint">{t?.kind === "scratch" ? "chat" : (t?.key ?? "")}</span>
                              <span className={clsx(!t && "text-faint italic")}>{t?.title || (t ? "Untitled" : "Deleted task")}</span>
                            </td>
                            <td className="px-3 py-1.5 text-right tabular-nums text-muted">{r.prompts || ""}</td>
                            <td className="px-3 py-1.5 text-right tabular-nums">{r.active ? hm(r.active) : ""}</td>
                            <td className="px-3 py-1.5 text-right tabular-nums text-muted">{r.agent ? hm(r.agent) : ""}</td>
                            <td className="hidden px-3 py-1.5 text-faint tabular-nums lg:table-cell">{when(r.first)}</td>
                            <td className="hidden px-3 py-1.5 text-faint tabular-nums lg:table-cell">{when(r.last)}</td>
                          </tr>
                        )
                      })}
                </Fragment>
              ))}
              <tr className="bg-panel font-medium">
                <td className="px-3 py-2">Total</td>
                <td className="px-3 py-2 text-right tabular-nums">{total.prompts}</td>
                <td className="px-3 py-2 text-right tabular-nums">{hm(total.active)}</td>
                <td className="px-3 py-2 text-right tabular-nums">{hm(total.agent)}</td>
                <td className="hidden lg:table-cell" colSpan={2} />
              </tr>
            </tbody>
          </table>
        </div>
      )}
    </section>
  )
}

export function PromptLog({ events, a, open: initiallyOpen = false, title = "Prompt log" }: { events: AEvent[]; a: Activity; open?: boolean; title?: string }) {
  const [open, setOpen] = useState(initiallyOpen)
  const [all, setAll] = useState(false)
  const list = events.toReversed()
  const shown = all ? list : list.slice(0, 100)
  const multiDay = events.length > 0 && dayKey(events[0]?.at ?? 0) !== dayKey(events.at(-1)?.at ?? 0)
  return (
    <section>
      <button className="mb-2 flex items-center gap-1.5 text-[13px] font-medium" onClick={() => setOpen(!open)}>
        <ChevronDown size={13} className={clsx("text-faint transition-transform", !open && "-rotate-90")} />
        {title}
        <span className="font-normal text-faint">· {events.length}</span>
      </button>
      {open &&
        (events.length === 0 ? (
          <EmptyBox className="py-5">No prompts</EmptyBox>
        ) : (
          <div className="divide-y divide-line overflow-hidden rounded-lg border border-line">
            {shown.map((e) => {
              const t = a.tasks[e.taskId]
              return (
                <button
                  key={`${e.taskId}-${e.at}-${e.kind}`}
                  onClick={() => openTask(t)}
                  className="flex w-full items-start gap-3 bg-panel/60 px-3 py-2 text-left hover:bg-raised"
                >
                  <span className="w-28 shrink-0 pt-px text-[11.5px] text-faint tabular-nums">
                    {multiDay ? localeString(e.at, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" }) : clock(e.at)}
                  </span>
                  <Swatch color={colorOf(a, e.taskId)} className="mt-1" />
                  <span className="w-24 shrink-0 truncate pt-px font-mono text-[11.5px] text-faint">{t?.kind === "scratch" ? "chat" : t?.key}</span>
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-[12.5px]">{t?.title ?? "Deleted task"}</span>
                    <span className={clsx("line-clamp-2 text-[12px]", e.kind === "prompt" ? "text-muted" : "text-faint italic")}>
                      {e.kind === "prompt" ? e.text : EVENT_LABEL[e.kind]}
                    </span>
                  </span>
                </button>
              )
            })}
            {!all && list.length > shown.length && (
              <button className="w-full bg-panel/60 px-3 py-2 text-center text-[12px] text-muted hover:bg-raised hover:text-fg" onClick={() => setAll(true)}>
                Show all {list.length}
              </button>
            )}
          </div>
        ))}
    </section>
  )
}
