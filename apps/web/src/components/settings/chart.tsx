import { clsx } from "clsx"
import { useState, type MouseEvent as ReactMouseEvent, type ReactNode } from "react"
import { localeDateString } from "../ui/dates"

type Tip = { x: number; y: number; content: ReactNode } | null

export function useTip() {
  const [tip, setTip] = useState<Tip>(null)
  const bind = (content: () => ReactNode) => ({
    onMouseMove: (e: ReactMouseEvent) => setTip({ x: e.clientX, y: e.clientY, content: content() }),
    onMouseLeave: () => setTip(null),
  })
  const flip = tip ? tip.x > window.innerWidth - 300 : false
  const node = tip && (
    <div
      className="pointer-events-none fixed z-50 max-w-xs rounded-md border border-line-strong bg-raised px-2.5 py-1.5 text-[12px] shadow-xl shadow-black/40"
      style={{ left: flip ? tip.x - 12 : tip.x + 14, top: tip.y + 14, transform: flip ? "translateX(-100%)" : undefined }}
    >
      {tip.content}
    </div>
  )
  return { bind, node }
}

export function Swatch({ color, className }: { color: string; className?: string }) {
  return <span className={clsx("inline-block h-2.5 w-2.5 shrink-0 rounded-[3px]", className)} style={{ background: color }} />
}

export function StatTile({ label, value, hint, hero }: { label: string; value: string; hint: ReactNode; hero?: boolean | undefined }) {
  return (
    <div className="rounded-lg border border-line bg-panel/60 px-4 py-3">
      <div className="text-[11.5px] text-faint">{label}</div>
      <div className={clsx("mt-1 leading-8 font-semibold tabular-nums", hero ? "text-[26px]" : "text-[20px]")}>{value}</div>
      <div className="mt-0.5 text-[11.5px] text-faint">{hint}</div>
    </div>
  )
}

export function StatGrid({
  items,
  cols = "grid-cols-2 sm:grid-cols-4",
}: {
  items: ReadonlyArray<readonly [string, string, ReactNode, boolean?]>
  cols?: string | undefined
}) {
  return (
    <div className={clsx("grid gap-3", cols)}>
      {items.map(([label, value, hint, hero]) => (
        <StatTile key={label} label={label} value={value} hint={hint} hero={hero} />
      ))}
    </div>
  )
}

export function EmptyBox({ children, className }: { children: string; className?: string }) {
  return <div className={clsx("rounded-lg border border-dashed border-line px-4 py-6 text-center text-[12.5px] text-faint", className)}>{children}</div>
}

export function DataTable(p: {
  headers: ReadonlyArray<readonly [string, ("r" | "l")?, string?]>
  children: ReactNode
  more?: { total: number; shown: number; onShow: () => void } | undefined
  className?: string | undefined
}) {
  return (
    <div className={clsx("overflow-x-auto rounded-lg border border-line bg-panel/60", p.className)}>
      <table className="w-full text-[12.5px]">
        <thead>
          <tr className="border-b border-line text-[11px] font-medium text-faint">
            {p.headers.map(([label, align, title]) => (
              <th key={label} title={title} className={clsx("px-3 py-2 font-medium", align === "r" ? "text-right" : "text-left")}>
                {label}
              </th>
            ))}
          </tr>
        </thead>
        <tbody className="divide-y divide-line/60">{p.children}</tbody>
      </table>
      {p.more && p.more.total > p.more.shown && (
        <button
          type="button"
          onClick={p.more.onShow}
          className="w-full border-t border-line py-2 text-center text-[12px] text-muted hover:bg-white/[0.03] hover:text-fg"
        >
          Show all {p.more.total}
        </button>
      )}
    </div>
  )
}

export function DailyBarChart<D>(p: {
  title?: string
  days: ReadonlyArray<number>
  items: ReadonlyArray<D>
  ticks: ReadonlyArray<{ pct: number; label: string }>
  pad?: "pl-9" | "pl-12"
  height?: string
  gap?: boolean
  dayNum: (d: number) => number
  isToday?: (d: number) => boolean
  renderBar: (item: D, i: number) => ReactNode
  renderTip: (item: D, i: number) => ReactNode
  footer?: ReactNode
}) {
  const { bind, node } = useTip()
  const pad = p.pad ?? "pl-12"
  const left = pad === "pl-9" ? { line: "left-9", label: "-left-9 w-7" } : { line: "left-12", label: "-left-12 w-10" }
  const every = Math.ceil(p.days.length / 16)
  return (
    <div className="rounded-lg border border-line bg-panel/60 p-4">
      {p.title && <div className="mb-3 text-[12.5px] text-muted">{p.title}</div>}
      <div className={clsx("relative", p.height ?? "h-52", pad)}>
        {p.ticks.map((t) => (
          <div key={t.label} className={clsx("absolute right-0 border-t border-white/[0.06]", left.line)} style={{ bottom: `${t.pct}%` }}>
            <span className={clsx("absolute -top-2 text-right text-[10.5px] text-faint tabular-nums", left.label)}>{t.label}</span>
          </div>
        ))}
        <div className="relative flex h-full items-end gap-[2px]">
          {p.items.map((item, i) => (
            <div
              key={p.days[i]}
              className={clsx("flex h-full min-w-0 flex-1 cursor-default flex-col-reverse rounded-sm hover:bg-white/[0.03]", p.gap && "gap-[2px]")}
              {...bind(() => p.renderTip(item, i))}
            >
              {p.renderBar(item, i)}
            </div>
          ))}
        </div>
      </div>
      <div className={clsx("mt-1 flex gap-[2px]", pad)}>
        {p.days.map((d, i) => (
          <div key={d} className={clsx("min-w-0 flex-1 text-center text-[10.5px] tabular-nums", p.isToday?.(d) ? "text-fg" : "text-faint")}>
            {i % every === 0 ? (p.days.length <= 7 ? localeDateString(d, { weekday: "short", day: "numeric" }) : p.dayNum(d)) : ""}
          </div>
        ))}
      </div>
      {p.footer}
      {node}
    </div>
  )
}
