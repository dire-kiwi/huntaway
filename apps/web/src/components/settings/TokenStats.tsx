import { clsx } from "clsx"
import { TriangleAlert } from "lucide-react"
import { useState, type ReactNode } from "react"
import { navigate } from "../../state/route"
import { localeDateString } from "../ui/dates"
import { addDays, NEUTRAL, PALETTE, partsOf, SCRATCH, startOfDay, type ATask } from "./analytics/analytics"
import { DailyBarChart, EmptyBox, StatTile, Swatch } from "./chart"
import {
  add,
  allTokens,
  byDay,
  byImplementer,
  byReviewer,
  byTask,
  codexWrites,
  effortLabel,
  fedTokens,
  format,
  groupBy,
  hitRate,
  issuesByModelAndEffort,
  METRIC_LABEL,
  ownerOf,
  perPurpose,
  POOR_HIT,
  POOR_HIT_MIN,
  poorHit,
  PURPOSE_HINT,
  PURPOSE_LABEL,
  purposeOf,
  PURPOSES,
  reviewsByTask,
  runtimeName,
  summarise,
  ticks,
  tokens,
  total,
  usd,
  value,
  zero,
  type IssueCell,
  type Metric,
  type Purpose,
  type ReviewSummary,
  type TaskUsage,
  type TokenData,
  type Totals,
  type URow,
} from "./tokenStatsData"

const COLOR: Record<Purpose, string> = perPurpose((p) => PALETTE[PURPOSES.indexOf(p)] ?? NEUTRAL)
const pct = (n: number, of: number) => (of ? `${Math.round((n * 100) / of)}%` : "–")
const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`
const uses = (t: Totals) => [t.runs || !t.calls ? plural(t.runs, "run") : "", t.calls ? plural(t.calls, "call") : ""].filter(Boolean).join(" and ")
const openTask = (t: ATask | undefined) => t && navigate({ name: "task", taskId: t.id })
const th = "px-3 py-2 text-right font-normal"
const td = "px-3 py-1.5 text-right tabular-nums"
const daysOf = (from: number, to: number) => {
  const days: number[] = []
  for (let d = startOfDay(from); d < to; d = addDays(d, 1)) days.push(d)
  return days
}
const rate = (t: Totals) => {
  const h = hitRate(t)
  return h === null ? "–" : `${Math.round(h * 100)}%`
}
const writeSplit = (t: Totals) =>
  [
    ...(t.cacheWrite1h || t.cacheWrite5m ? [`1h ${tokens(t.cacheWrite1h)}`, `5m ${tokens(t.cacheWrite5m)}`] : []),
    ...(t.cacheWriteUnsplit ? [`${tokens(t.cacheWriteUnsplit)} unknown`] : []),
    ...(codexWrites(t) > 0 ? [`${tokens(codexWrites(t))} not Claude's, n/a`] : []),
  ].join(", ")
const cacheTitle = (t: Totals) => {
  const split = writeSplit(t)
  return `${tokens(t.cacheRead)} cache reads · ${tokens(t.cacheWrite)} cache writes${split ? ` (${split})` : ""} · ${tokens(t.input)} uncached input`
}
const POOR_HINT = `Under ${Math.round(POOR_HIT * 100)}% of ${tokens(POOR_HIT_MIN)}+ input tokens read from the cache: it was written (or missed) more than read, as when a session's cache expired or its prompt changed`

export function TokenStats({ data, project }: { data: TokenData; project: string }) {
  const [metric, setMetric] = useState<Metric>("tokens")
  const keep = (threadId: string | null) => project === "all" || (threadId !== null && (data.tasks[ownerOf(data, threadId)]?.projectId ?? SCRATCH) === project)
  const rows = data.rows.filter((r) => keep(r.threadId))
  const scoped = { ...data, rows, reviews: data.reviews.filter((r) => keep(r.taskId)) }
  return (
    <>
      <div className="flex items-center gap-3">
        <span className="text-[12px] text-faint">Measure</span>
        <div className="flex items-center gap-1 rounded-lg border border-line bg-panel p-0.5">
          {(["tokens", "output", "cost"] as const).map((m) => (
            <button
              key={m}
              onClick={() => setMetric(m)}
              title={m === "cost" ? "What Claude Code said it cost. Codex and ACP agents don't say, so their runs count as nothing here." : undefined}
              className={clsx("rounded-md px-2 py-0.5 text-[12px]", metric === m ? "bg-raised text-fg" : "text-muted hover:text-fg")}
            >
              {METRIC_LABEL[m]}
            </button>
          ))}
        </div>
        {data.pending > 0 && (
          <span className="text-[11.5px] text-faint">{plural(data.pending, "finished run is", "finished runs are")} still being counted</span>
        )}
      </div>
      <Tiles rows={rows} />
      <DailyChart data={scoped} metric={metric} />
      <Cache data={scoped} />
      <div className="grid gap-6 lg:grid-cols-2">
        <BreakdownTable
          title="What they were spent on"
          first="Spent on"
          metric={metric}
          groups={groupBy(scoped.rows, (r) => purposeOf(scoped, r), metric)}
          renderFirst={(g) => (
            <td className="px-3 py-1.5" title={PURPOSE_HINT[g.key]}>
              <span className="flex items-center gap-2">
                <Swatch color={COLOR[g.key]} />
                {PURPOSE_LABEL[g.key]}
                <span className="text-faint">· {uses(g.totals)}</span>
              </span>
            </td>
          )}
        />
        <BreakdownTable
          title="Models"
          first="Model"
          metric={metric}
          groups={groupBy(rows, (r) => `${r.runtime}\u0000${r.model}`, metric)}
          renderFirst={(g) => {
            const [runtime, model] = g.key.split("\u0000")
            return (
              <td className="truncate px-3 py-1.5" title={`${model}, in ${uses(g.totals)}`}>
                {model} <span className="text-faint">· {runtimeName(runtime)}</span>
              </td>
            )
          }}
        />
      </div>
      <Tasks data={scoped} metric={metric} />
      <Reviews data={scoped} />
    </>
  )
}

function Tiles({ rows }: { rows: URow[] }) {
  const t = rows.length ? total(rows) : null
  const others = rows.filter((r) => r.runtime === "codex" || r.runtime === "acp")
  const otherTokens = others.reduce((n, r) => n + allTokens(r), 0)
  const otherNames = [...new Set(others.map((r) => runtimeName(r.runtime)))].join(" and ")
  return (
    <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
      <StatTile label="All tokens" value={tokens(t ? allTokens(t) : 0)} hint={t ? `${tokens(t.cacheRead)} of them cache reads` : "none counted"} />
      <StatTile label="Output tokens" value={tokens(t?.output ?? 0)} hint={t ? `${tokens(t.input + t.cacheWrite)} input and cache writes` : "–"} />
      <StatTile
        label="Cost"
        value={usd(t?.cost ?? 0)}
        hint={others.length ? `Claude's; ${otherNames} used ${tokens(otherTokens)} tokens` : "as Claude Code reports it"}
      />
      <StatTile
        label="Runs"
        value={String(t?.runs ?? 0)}
        hint={`on ${plural(new Set(rows.map((r) => r.model)).size, "model")}${t?.calls ? `, and ${plural(t.calls, "title or window call")}` : ""}`}
      />
    </div>
  )
}

function DailyChart({ data, metric }: { data: TokenData; metric: Metric }) {
  const days = daysOf(data.from, data.to)
  const perDay = byDay(data, data.rows, days)
  const totals = perDay.map((d) => PURPOSES.reduce((n, p) => n + value(d.parts[p], metric), 0))
  const max = Math.max(...totals, 0)
  const { top, ticks: lines } = ticks(max)
  const shown = PURPOSES.filter((p) => perDay.some((d) => value(d.parts[p], metric) > 0))
  return (
    <section>
      <h2 className="mb-2 text-[13px] font-medium">{METRIC_LABEL[metric]} by day</h2>
      {max === 0 ? (
        <EmptyBox>Nothing counted in this range</EmptyBox>
      ) : (
        <DailyBarChart
          days={days}
          items={perDay}
          gap
          ticks={lines.map((v) => ({ pct: (v * 100) / top, label: metric === "cost" ? `$${v}` : tokens(v) }))}
          dayNum={(d) => partsOf(d).day}
          renderBar={(d) => {
            const segs = PURPOSES.map((p) => ({ p, v: value(d.parts[p], metric) })).filter((s) => s.v > 0)
            return segs.map(({ p, v }, j) => (
              <div
                key={p}
                className={clsx("w-full shrink-0", j === segs.length - 1 && "rounded-t-[4px]")}
                style={{ height: `calc(${(v * 100) / top}% - 2px)`, minHeight: 2, background: COLOR[p] }}
              />
            ))
          }}
          renderTip={(d, i) => {
            const segs = PURPOSES.map((p) => ({ p, v: value(d.parts[p], metric) })).filter((s) => s.v > 0)
            return (
              <>
                <div className="mb-1 font-medium">{localeDateString(d.day, { weekday: "short", day: "numeric", month: "short" })}</div>
                {segs.length === 0 && <div className="text-faint">Nothing</div>}
                {segs.map(({ p, v }) => (
                  <div key={p} className="flex items-center gap-1.5">
                    <Swatch color={COLOR[p]} />
                    <span className="min-w-0 flex-1 truncate text-muted">{PURPOSE_LABEL[p]}</span>
                    <span className="pl-3 tabular-nums">{format(v, metric)}</span>
                  </div>
                ))}
                {segs.length > 1 && <div className="mt-1 border-t border-line pt-1 text-right tabular-nums">{format(totals[i] ?? 0, metric)}</div>}
              </>
            )
          }}
          footer={
            <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11.5px] text-muted">
              {shown.map((p) => (
                <span key={p} className="flex items-center gap-1.5" title={PURPOSE_HINT[p]}>
                  <Swatch color={COLOR[p]} />
                  {PURPOSE_LABEL[p]}
                </span>
              ))}
            </div>
          }
        />
      )}
    </section>
  )
}

function HitCell({ t }: { t: Totals }) {
  const poor = poorHit(t)
  return (
    <td className={clsx(td, poor ? "text-amber-300" : "text-muted")} title={`${poor ? `Low cache hit rate. ${POOR_HINT}.\n` : ""}${cacheTitle(t)}`}>
      {poor && <TriangleAlert size={11} className="mr-1 inline align-[-1px]" />}
      {rate(t)}
    </td>
  )
}

function Cache({ data }: { data: TokenData }) {
  const t = total(data.rows)
  if (!fedTokens(t)) return null
  const days = daysOf(data.from, data.to)
  const poor = byTask(data, data.rows, "tokens").filter((u) => poorHit(u.totals)).length
  const perDay = byDay(data, data.rows, days).map((d) => {
    const sum = zero()
    for (const p of PURPOSES) add(sum, d.parts[p])
    return { day: d.day, t: sum }
  })
  return (
    <section className="space-y-3">
      <h2 className="text-[13px] font-medium">Prompt cache</h2>
      <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
        <StatTile label="Cache hit rate" value={rate(t)} hint={`of ${tokens(fedTokens(t))} input tokens read from the cache`} />
        <StatTile label="Cache reads" value={tokens(t.cacheRead)} hint={`${tokens(t.input)} uncached input`} />
        <StatTile label="Cache writes" value={tokens(t.cacheWrite)} hint={writeSplit(t) || "none"} />
        <StatTile
          label="Low hit rate"
          value={String(poor)}
          hint={
            <span title={POOR_HINT}>
              {poor === 1 ? "task" : "tasks"} under {Math.round(POOR_HIT * 100)}%, flagged in the tables
            </span>
          }
        />
      </div>
      {days.length >= 2 && (
        <DailyBarChart
          title="Hit rate by day"
          height="h-28"
          days={days}
          items={perDay}
          ticks={[0, 50, 100].map((v) => ({ pct: v, label: `${v}%` }))}
          dayNum={(d) => partsOf(d).day}
          renderBar={({ t: dt }) => {
            const h = hitRate(dt)
            return h !== null ? (
              <div
                className={clsx("w-full shrink-0 rounded-t-[4px]", poorHit(dt) && "bg-amber-400")}
                style={{ height: `${h * 100}%`, minHeight: 2, background: poorHit(dt) ? undefined : PALETTE[0] }}
              />
            ) : null
          }}
          renderTip={({ day, t: dt }) => {
            const h = hitRate(dt)
            return (
              <>
                <div className="mb-1 font-medium">{localeDateString(day, { weekday: "short", day: "numeric", month: "short" })}</div>
                {h === null ? (
                  <div className="text-faint">Nothing</div>
                ) : (
                  <>
                    <div className="tabular-nums">{rate(dt)} cache hit rate</div>
                    <div className="mt-0.5 text-muted tabular-nums">{cacheTitle(dt)}</div>
                  </>
                )}
              </>
            )
          }}
        />
      )}
    </section>
  )
}

function BreakdownTable<K extends string>(p: {
  title: string
  first: string
  metric: Metric
  groups: { key: K; totals: Totals }[]
  renderFirst: (g: { key: K; totals: Totals }) => ReactNode
}) {
  const whole = p.groups.reduce((n, g) => n + value(g.totals, p.metric), 0)
  return (
    <section>
      <h2 className="mb-2 text-[13px] font-medium">{p.title}</h2>
      <div className="overflow-x-auto rounded-lg border border-line">
        <table className="w-full min-w-[34rem] table-fixed text-[12.5px]">
          <thead className="bg-panel text-left text-[11.5px] text-faint">
            <tr>
              <th className="px-3 py-2 font-normal">{p.first}</th>
              <th className={clsx(th, "w-16")} title="Input, cache reads and writes, and output">
                Tokens
              </th>
              <th className={clsx(th, "w-16")}>Output</th>
              <th className={clsx(th, "w-20")}>Cost</th>
              <th className={clsx(th, "w-20")} title="Cache hit rate: cache reads, of the input fed in (uncached input, cache reads and writes)">
                Cache hit
              </th>
              <th className={clsx(th, "w-16")} title={`Share of ${METRIC_LABEL[p.metric].toLowerCase()}`}>
                Share
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line">
            {p.groups.map((g) => {
              const t = g.totals
              return (
                <tr key={g.key} className="bg-panel/60">
                  {p.renderFirst(g)}
                  <td
                    className={td}
                    title={`${tokens(t.input)} input · ${tokens(t.cacheRead)} cache reads · ${tokens(t.cacheWrite)} cache writes · ${tokens(t.output)} output`}
                  >
                    {tokens(allTokens(t))}
                  </td>
                  <td className={clsx(td, "text-muted")} title={t.reasoning ? `${tokens(t.reasoning)} of it thinking` : undefined}>
                    {tokens(t.output)}
                  </td>
                  <td className={clsx(td, "text-muted")}>
                    {t.cost ? usd(t.cost) : ""}
                    {t.estimated && <span title="Some of it is estimated from what runs cost">*</span>}
                  </td>
                  <HitCell t={t} />
                  <td className={clsx(td, "text-faint")}>{pct(value(t, p.metric), whole)}</td>
                </tr>
              )
            })}
            {!p.groups.length && (
              <tr className="bg-panel/60">
                <td colSpan={6} className="px-3 py-3 text-center text-faint">
                  Nothing counted
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </section>
  )
}

const SPLIT: Purpose[] = ["task", "review", "summary", "compaction"]

function sumParts(u: TaskUsage, ps: Purpose[]): Totals | undefined {
  const parts = ps.map((p) => u.parts[p]).filter((t) => t !== undefined)
  if (!parts.length) return undefined
  const t = zero()
  for (const p of parts) add(t, p)
  return t
}

function Tasks({ data, metric }: { data: TokenData; metric: Metric }) {
  const [all, setAll] = useState(false)
  const tasks = byTask(data, data.rows, metric)
  if (!tasks.length) return null
  const list = all ? tasks : tasks.slice(0, 20)
  const part = (u: TaskUsage, p: Purpose) => {
    const t = p === "task" ? sumParts(u, ["task", "scratch", "group"]) : u.parts[p]
    return t && value(t, metric) ? format(value(t, metric), metric) : ""
  }
  return (
    <section>
      <h2 className="mb-2 text-[13px] font-medium">
        Tasks <span className="font-normal text-faint">· {METRIC_LABEL[metric].toLowerCase()}, with their reviews, summaries and compactions</span>
      </h2>
      <div className="overflow-x-auto rounded-lg border border-line">
        <table className="w-full min-w-[61rem] table-fixed text-[12.5px]">
          <thead className="bg-panel text-left text-[11.5px] text-faint">
            <tr>
              <th className="px-3 py-2 font-normal">Task</th>
              {SPLIT.map((p) => (
                <th key={p} className={clsx(th, "w-24")} title={PURPOSE_HINT[p]}>
                  {p === "task" ? "Its agent" : PURPOSE_LABEL[p]}
                </th>
              ))}
              <th className={clsx(th, "w-24")}>Total</th>
              <th className={clsx(th, "w-20")} title={`Cache hit rate, with its reviews', summaries' and compactions'. Flagged: ${POOR_HINT}`}>
                Cache hit
              </th>
              <th className="w-36 px-3 py-2 font-normal">Model</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line">
            {list.map((u) => {
              const t = data.tasks[u.taskId]
              const proj = data.projects[t?.projectId ?? SCRATCH] ?? data.projects[SCRATCH]
              return (
                <tr key={u.taskId} className="cursor-pointer bg-panel/60 hover:bg-raised" onClick={() => openTask(t)}>
                  <td className="py-1.5 pr-3 pl-2">
                    <span className="flex min-w-0 items-center gap-1">
                      <span className="w-[21px] shrink-0" />
                      <span className="flex min-w-0 items-center gap-2">
                        <Swatch color={proj?.color ?? NEUTRAL} />
                        <span className="w-16 shrink-0 truncate font-mono text-[11.5px] text-faint">{t?.key}</span>
                        <span className="min-w-0 truncate">{t?.title ?? "Deleted task"}</span>
                      </span>
                    </span>
                  </td>
                  {SPLIT.map((p) => (
                    <td key={p} className={clsx(td, "text-muted")}>
                      {part(u, p)}
                    </td>
                  ))}
                  <td className={clsx(td, "font-medium")}>{format(value(u.totals, metric), metric)}</td>
                  <HitCell t={u.totals} />
                  <td
                    className="truncate px-3 py-1.5 text-muted"
                    title={u.models.map((m) => `${m.model}: ${format(value(m.totals, metric), metric)}`).join("\n")}
                  >
                    {u.models[0]?.model}
                    {u.models.length > 1 && <span className="text-faint"> +{u.models.length - 1}</span>}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
        {!all && tasks.length > list.length && (
          <button
            className="w-full border-t border-line bg-panel/60 px-3 py-2 text-center text-[12px] text-muted hover:bg-raised hover:text-fg"
            onClick={() => setAll(true)}
          >
            Show all {tasks.length}
          </button>
        )}
      </div>
    </section>
  )
}

function issueCell(c: IssueCell | undefined, who: string) {
  if (!c) return <span className="text-faint">–</span>
  return (
    <span
      title={`${who}: ${plural(c.serious, "serious issue")} in ${plural(c.reviews, "review")} of ${plural(c.tasks, "task")}, ${c.withIssues} of the reviews found some`}
    >
      {c.serious} <span className="text-faint">· {(c.serious / c.tasks).toFixed(1)}/task</span>
    </span>
  )
}

function Reviews({ data }: { data: TokenData }) {
  const tasks = reviewsByTask(data)
  const s = summarise(data.reviews, tasks)
  const { efforts, models, total: overall } = issuesByModelAndEffort(data, data.reviews)
  return (
    <section className="space-y-3">
      <h2 className="text-[13px] font-medium">Reviews</h2>
      {!s.reviews ? (
        <EmptyBox>No reviews in this range</EmptyBox>
      ) : (
        <>
          <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
            <StatTile
              label="Reviews"
              value={String(s.reviews)}
              hint={`of ${plural(s.tasks, "task")}, in ${plural(new Set(data.reviews.map((r) => `${r.taskId} ${r.round}`)).size, "round")}`}
            />
            <StatTile
              label="Found serious issues"
              value={pct(s.withIssues, s.reviews)}
              hint={`${plural(s.serious, "issue")} in ${plural(s.withIssues, "review")}`}
            />
            <StatTile label="Passed the first round" value={pct(s.firstPassed, s.tasks)} hint={`${s.firstPassed} of ${plural(s.tasks, "task")}`} />
            <StatTile
              label="Noted minor issues"
              value={pct(s.minorNoted, s.reviews)}
              hint={
                <span title="Follow-up tasks the reviewed task's agent created after a review that noted minor issues">
                  {s.minorTasksFollowedUp} of {plural(s.minorTasks, "task")} got {plural(s.followUps, "follow-up")}
                </span>
              }
            />
          </div>
          <div>
            <h3
              className="mb-2 text-[12.5px] text-muted"
              title="Serious issues the reviews found, by the model each reviewed task's agent used and the effort it was set to work at. Per task: serious issues divided by the tasks reviewed."
            >
              Serious issues by model and effort
            </h3>
            <div className="overflow-x-auto rounded-lg border border-line">
              <table className="w-full min-w-[34rem] text-[12.5px]">
                <thead className="bg-panel text-left text-[11.5px] text-faint">
                  <tr>
                    <th className="px-3 py-2 font-normal">Model</th>
                    <th className={th}>All efforts</th>
                    {efforts.map((e) => (
                      <th key={e} className={th} title={e === "default" ? "The agent's own default effort, or one the host doesn't say" : undefined}>
                        {effortLabel(e)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody className="divide-y divide-line">
                  {[...models, overall].map((m) => (
                    <tr key={m.model} className={clsx(m === overall ? "bg-raised/40 font-medium" : "bg-panel/60")}>
                      <td className="truncate px-3 py-1.5" title={m.model}>
                        {m.model}
                      </td>
                      <td className={td}>{issueCell(m.all, `${m.model}, all efforts`)}</td>
                      {efforts.map((e) => (
                        <td key={e} className={td}>
                          {issueCell(m.byEffort[e], `${m.model}, ${effortLabel(e)} effort`)}
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
          <div className="grid gap-6 lg:grid-cols-2">
            <ReviewTable
              title="By the model that did the work"
              first="Model"
              hint="The model each reviewed task's own agent used most"
              rows={byImplementer(data, tasks).map((m) => ({ key: m.model, s: m.summary }))}
              implementer
            />
            <ReviewTable title="By reviewer" first="Reviewer" rows={byReviewer(data.reviews).map((r) => ({ key: r.reviewer, s: r.summary }))} />
          </div>
        </>
      )}
    </section>
  )
}

function ReviewTable(p: { title: string; first: string; hint?: string; rows: { key: string; s: ReviewSummary }[]; implementer?: boolean }) {
  const cols = p.implementer
    ? [
        { label: "Tasks", w: "w-16" },
        { label: "First pass", w: "w-24", title: "Tasks whose first round of review found no serious issues, if it was before this range too" },
        {
          label: "Rounds of fixes",
          w: "w-28",
          title: "Rounds of review that found serious issues, per task: all of its rounds, if some were outside this range",
        },
      ]
    : [
        { label: "Reviews", w: "w-16" },
        { label: "Found issues", w: "w-24", title: "Reviews that found serious issues" },
        { label: "Minor listed", w: "w-28", title: "Minor issues listed, by the reviews that list them" },
      ]
  return (
    <div>
      <h3 className="mb-2 text-[12.5px] text-muted" title={p.hint}>
        {p.title}
      </h3>
      <div className="overflow-x-auto rounded-lg border border-line">
        <table className="w-full min-w-[34rem] table-fixed text-[12.5px]">
          <thead className="bg-panel text-left text-[11.5px] text-faint">
            <tr>
              <th className="px-3 py-2 font-normal">{p.first}</th>
              {cols.map((c) => (
                <th key={c.label} className={clsx(th, c.w)} title={c.title}>
                  {c.label}
                </th>
              ))}
              <th className={clsx(th, "w-20")}>Serious</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line">
            {p.rows.map(({ key, s }) => (
              <tr key={key} className="bg-panel/60">
                <td className="truncate px-3 py-1.5" title={key}>
                  {key}
                </td>
                {p.implementer ? (
                  <>
                    <td className={td}>{s.tasks}</td>
                    <td className={td}>
                      {pct(s.firstPassed, s.tasks)} <span className="text-faint">· {s.firstPassed}</span>
                    </td>
                    <td className={clsx(td, "text-muted")}>{s.tasks ? (s.roundsWithIssues / s.tasks).toFixed(1) : "–"}</td>
                  </>
                ) : (
                  <>
                    <td className={td}>{s.reviews}</td>
                    <td className={td}>
                      {pct(s.withIssues, s.reviews)} <span className="text-faint">· {s.withIssues}</span>
                    </td>
                    <td className={clsx(td, "text-muted")} title={`${s.minorNoted} reviews noted minor issues`}>
                      {s.minorListed ? `${s.minor} in ${s.minorListed}` : "–"}
                    </td>
                  </>
                )}
                <td className={clsx(td, "text-muted")}>{s.serious}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  )
}
