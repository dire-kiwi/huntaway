import { clsx } from "clsx"
import { ArrowLeft, Bot, Check, ChevronRight, FileText, Loader2, LocateFixed, Maximize2, ShieldQuestion, Square, X } from "lucide-react"
import { Fragment, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { after } from "../../../state/timers"
import { plural, RunningDot } from "../../ui"
import { lineage, SubagentRowCtx, ThreadCtx, usePendingFocus, useThread } from "./context"
import { ItemList } from "./ItemList"
import { Collapsible } from "./items"
import { Markdown } from "./Markdown"
import { duration, subagentTitle, useSubagentFocus, useSubagentView, type Subagent } from "./subagentView"
import type { Call, Item, ToolResult } from "./threadModel"
import { CodeBlock } from "./tools"

function reportText(s: Subagent, result: ToolResult | undefined): string | null {
  if (!result || s.background) return s.summary ?? null
  const marker = "The report follows:\n"
  const i = result.content.indexOf(marker)
  return i < 0
    ? result.content
    : result.content
        .slice(i + marker.length)
        .split("\n")
        .map((l) => l.replace(/^ {2}/, ""))
        .join("\n")
}

export function SubagentStatusBadge({ s, compact }: { s: Subagent; compact?: boolean | undefined }) {
  const took = duration(s)
  return (
    <span className="flex shrink-0 items-center gap-1.5 text-[11.5px]">
      {s.background && <span className="rounded bg-white/5 px-1 py-px text-[10.5px] text-faint">background</span>}
      {s.status === "running" && s.awaitingApproval ? (
        <span className="flex items-center gap-1 text-st-attention">
          needs approval <ShieldQuestion size={12} />
        </span>
      ) : s.status === "running" ? (
        <>
          {!compact && s.activity && <span className="max-w-[16rem] truncate text-faint">{s.activity}</span>}
          <Loader2 size={12} className="animate-spin text-st-progress" />
        </>
      ) : s.status === "completed" ? (
        <>
          {took && <span className="text-faint">{took}</span>}
          <Check size={12} className="text-emerald-400" />
        </>
      ) : s.status === "failed" ? (
        <span className="flex items-center gap-1 text-red-400">
          failed <X size={12} />
        </span>
      ) : (
        <span className="flex items-center gap-1 text-faint">
          stopped <Square size={9} />
        </span>
      )}
    </span>
  )
}

const subagentRow = (call: Call, sub: Subagent): ReactNode => <SubagentRow call={call} sub={sub} />
export const SubagentRows = ({ children }: { children: ReactNode }) => <SubagentRowCtx.Provider value={subagentRow}>{children}</SubagentRowCtx.Provider>

const subagentKind = (s: Subagent) => (s.agentType && s.agentType !== "general-purpose" ? s.agentType : "Subagent")
const toolUses = (s: Subagent) => (s.toolUses != null ? plural(s.toolUses, "tool use") : null)
const NO_ITEMS: Item[] = []

export function SubagentRow({ call, sub }: { call: Call; sub: Subagent }) {
  const source = useContext(ThreadCtx)
  const taskId = useThread((t) => t.taskId)
  const show = useSubagentView((s) => s.show)
  const [open, setOpen] = useState(false)
  const [flash, setFlash] = useState(false)
  const ref = useRef<HTMLDivElement>(null)
  const focus = usePendingFocus()
  const handle = useSubagentFocus((s) => s.handle)
  const [seen, setSeen] = useState<typeof focus>(null)
  if (focus !== seen) {
    setSeen(focus)
    if (focus && (focus.id === sub.id || (source && lineage(source.data.subagents, focus.id).includes(sub.id)))) setOpen(true)
    if (focus?.id === sub.id) setFlash(true)
  }
  useEffect(() => {
    if (!focus || focus.id !== sub.id) return
    requestAnimationFrame(() => ref.current?.scrollIntoView({ block: "start", behavior: "smooth" }))
    handle(focus.n)
  }, [focus, sub.id, handle])
  useEffect(() => (flash ? after("1.5 seconds", () => setFlash(false)) : undefined), [flash])

  const meta = [sub.model, toolUses(sub)].filter(Boolean)
  return (
    <div ref={ref} data-tool-row className={clsx("scroll-mt-4 rounded transition-colors", flash && "bg-accent/10")}>
      <div className="group flex items-center rounded hover:bg-white/[0.03]">
        <button onClick={() => setOpen(!open)} className="flex min-w-0 flex-1 items-center gap-2 px-2 py-1 text-left text-[12.5px]">
          <ChevronRight size={12} className={clsx("shrink-0 text-faint transition-transform", open && "rotate-90")} />
          <span className="shrink-0 text-muted">
            <Bot size={13} />
          </span>
          <span className="shrink-0 text-muted">{subagentKind(sub)}</span>
          <span className="min-w-0 truncate text-[12.5px] text-[#b9b9c8]">{subagentTitle(sub)}</span>
          <span className="ml-auto">
            <SubagentStatusBadge s={sub} />
          </span>
        </button>
        <button
          onClick={() => show(taskId, sub.id)}
          title="Open its thread"
          aria-label="Open subagent thread"
          className="mr-1 shrink-0 rounded p-1 text-faint hover:bg-white/5 hover:text-fg"
        >
          <Maximize2 size={12} />
        </button>
      </div>
      {open && (
        <div className="mt-1 mb-2 ml-[13px] space-y-3 border-l border-line pr-2 pl-4">
          {meta.length > 0 && <div className="text-[11.5px] text-faint">{meta.join(" · ")}</div>}
          {sub.prompt && <Collapsible label="Prompt" icon={<FileText size={13} />} text={sub.prompt} />}
          <SubagentItems sub={sub} result={call.result} />
        </div>
      )}
    </div>
  )
}

function SubagentItems({ sub, result, withPrompts }: { sub: Subagent; result?: ToolResult | undefined; withPrompts?: boolean | undefined }) {
  const own = useThread((t) => t.childItems.get(sub.id))
  const running = useThread((t) => t.running)
  const hostId = useThread((t) => t.hostId)
  const cwd = useThread((t) => t.cwd)
  const items = useMemo(() => (withPrompts ? (own ?? NO_ITEMS) : (own ?? NO_ITEMS).filter((i) => i.type !== "permission")), [own, withPrompts])
  const report = reportText(sub, result)
  const hasText = items.some((i) => i.type === "text")
  const follow = useThread((t) => t.follow)
  const shown = useRef<unknown[] | null>(null)
  useLayoutEffect(() => {
    const now = [items, sub, result]
    if (shown.current?.some((x, i) => x !== now[i])) follow()
    shown.current = now
  }, [follow, items, sub, result])
  return (
    <>
      <ItemList items={items} running={running && sub.status === "running"} hostId={hostId} cwd={cwd} />
      {sub.status === "running" && (
        <div className="flex items-center gap-2 text-[12px] text-muted">
          <RunningDot /> {sub.activity ?? "Working…"}
        </div>
      )}
      {sub.status === "failed" && result?.isError ? <CodeBlock text={result.content} tone="error" /> : !hasText && report && <Markdown text={report} />}
      {sub.status === "stopped" && !report && <div className="text-[12px] text-faint">Stopped before it finished.</div>}
    </>
  )
}

export function SubagentThread({ sub }: { sub: Subagent }) {
  const result = useThread((t) => t.results.get(sub.id))
  const meta = [subagentKind(sub), sub.model, toolUses(sub)].filter(Boolean)
  return (
    <>
      <div className="text-[11.5px] text-faint">{meta.join(" · ")}</div>
      {sub.prompt && (
        <div className="flex justify-end">
          <div className="max-w-[85%] rounded-2xl rounded-br-md border border-line-strong bg-raised px-3.5 py-2 text-[13.5px] whitespace-pre-wrap">
            {sub.prompt}
          </div>
        </div>
      )}
      <SubagentItems sub={sub} result={result} withPrompts />
    </>
  )
}

export function SubagentBar({ sub }: { sub: Subagent }) {
  const subagents = useThread((t) => t.subagents)
  const taskId = useThread((t) => t.taskId)
  const show = useSubagentView((s) => s.show)
  const reveal = useSubagentFocus((s) => s.reveal)
  const outer = lineage(subagents, sub.id)
    .slice(1)
    .toReversed()
    .flatMap((id) => subagents.get(id) ?? [])
  return (
    <div className="flex h-10 shrink-0 items-center gap-1.5 border-b border-line px-3 text-[12.5px]">
      <button
        onClick={() => show(taskId, sub.parent)}
        title={sub.parent ? "Back to the subagent that started it" : "Back to the main thread (Esc)"}
        className="shrink-0 rounded p-1 text-muted hover:bg-white/5 hover:text-fg"
      >
        <ArrowLeft size={14} />
      </button>
      <button onClick={() => show(taskId, null)} className="shrink-0 text-muted hover:text-fg">
        Main thread
      </button>
      {outer.map((o) => (
        <Fragment key={o.id}>
          <ChevronRight size={12} className="shrink-0 text-faint" />
          <button onClick={() => show(taskId, o.id)} className="min-w-0 shrink truncate text-muted hover:text-fg">
            {subagentTitle(o)}
          </button>
        </Fragment>
      ))}
      <ChevronRight size={12} className="shrink-0 text-faint" />
      <Bot size={13} className="shrink-0 text-muted" />
      <span className="min-w-0 truncate text-fg">{subagentTitle(sub)}</span>
      <span className="ml-auto flex shrink-0 items-center gap-2 pl-2">
        <SubagentStatusBadge s={sub} compact />
        <button
          onClick={() => {
            show(taskId, null)
            reveal(taskId, sub.id)
          }}
          title="Show where it is in the main thread"
          className="flex items-center gap-1 rounded px-1.5 py-0.5 text-[12px] text-muted hover:bg-white/5 hover:text-fg"
        >
          <LocateFixed size={12} /> Show in thread
        </button>
      </span>
    </div>
  )
}
