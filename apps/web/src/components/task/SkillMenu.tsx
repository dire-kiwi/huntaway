import { useAtomValue } from "@effect/atom-react"
import { query as hostQuery, type HostTask as Task, type QueryResult } from "@huntaway/client"
import { clsx } from "clsx"
import { AsyncResult, Atom } from "effect/reactivity"
import { Layers, Loader2, Palette, Sparkles } from "lucide-react"
import { useEffect, useRef, useState, type KeyboardEvent } from "react"
import { resultError, resultValue } from "../ui"
import { hasTurns } from "./turns"

export interface SkillItem {
  name: string
  description: string
  prefix: "/" | "$"
  builtin?: boolean | undefined
  args?: string | undefined
  run?: (() => void) | undefined
  style?: "current" | true | undefined
}

const OUTPUT_STYLE = "output-style"
const notAsked: Atom.Atom<QueryResult<"tasks.skills">> = Atom.make<QueryResult<"tasks.skills">>(AsyncResult.initial())
const builtin = (name: string, description: string, args: string, run?: () => void): SkillItem => ({ name, description, prefix: "/", builtin: true, args, run })

export function useSkillMenu(task: Task, text: string, setText: (t: string) => void, rewind?: () => void) {
  const key = `${task.host_id}/${task.id}/${task.claude_config_id ?? ""}`
  const [asked, setAsked] = useState<string | null>(null)
  const [selected, setSelected] = useState(0)
  const [dismissed, setDismissed] = useState(false)
  const result = useAtomValue(asked === key ? hostQuery("tasks.skills", task.host_id, { id: task.id }) : notAsked)
  const data = asked === key ? (resultValue(result) ?? null) : null
  const failed = asked === key && resultError(result) !== null

  const agent = data?.agent
  const m = /^\s*([/$])(\S*)$/.exec(text)
  const query = m && (m[1] === "/" || (agent !== "claude" && agent !== "acp")) ? (m[2] ?? "").toLowerCase() : null
  const trigger = m?.[1]
  const styles = agent !== "codex" && agent !== "acp"
  const typing = styles ? /^\s*\/output-style\s+(\S*)$/.exec(text) : null
  const styleArg = typing ? (typing[1] ?? "") : null
  const styleQuery = styleArg?.toLowerCase() ?? null
  const asking = query !== null || styleQuery !== null

  const menuQuery = query !== null ? `/${query}` : styleQuery !== null ? ` ${styleQuery}` : null
  const [lastQuery, setLastQuery] = useState(menuQuery)
  if (lastQuery !== menuQuery) {
    setLastQuery(menuQuery)
    setSelected(0)
    if (menuQuery === null) setDismissed(false)
  }
  if (asking && asked !== key) setAsked(key)
  const currentStyle = task.output_style ?? data?.output_style ?? null

  const all: SkillItem[] = [
    ...(agent === "acp"
      ? []
      : [
          builtin(
            "compact",
            task.session_id ? "Summarise the conversation so far to free up context" : "Nothing to compact until the agent has started",
            "[instructions]",
          ),
        ]),
    ...(task.kind === "task" ? [builtin("plan", "Publish a plan with docs and go over it with you before the work", "[what to plan]")] : []),
    builtin(
      "new",
      task.running
        ? "Stop the agent first: then start a new conversation with it, keeping this thread"
        : "Start a new conversation with the agent, keeping this thread",
      "[first message]",
    ),
    ...(rewind && hasTurns(task)
      ? [
          builtin(
            "rewind",
            task.running
              ? "Stop the agent first: then go back to before one of your messages, to reword it"
              : "Go back to before one of your messages, to reword it and send it again",
            "",
            rewind,
          ),
        ]
      : []),
    ...(styles ? [builtin(OUTPUT_STYLE, `How the agent writes its replies${currentStyle === null ? "" : ` (now ${currentStyle})`}`, "[style]")] : []),
  ]
  all.push(
    ...(data?.skills ?? [])
      .map((s): SkillItem => ({ name: s.name, description: s.description, prefix: agent === "codex" ? "$" : "/" }))
      .filter((s) => !all.some((b) => b.prefix === s.prefix && b.name === s.name)),
  )
  const styleItems = (data?.output_styles ?? []).map((st): SkillItem => ({
    name: st.name,
    description: st.description,
    prefix: "/",
    style: st.name === currentStyle ? "current" : true,
  }))
  const startsFirst = (q: string) => (a: SkillItem, b: SkillItem) => Number(!a.name.toLowerCase().startsWith(q)) - Number(!b.name.toLowerCase().startsWith(q))
  const items =
    styleQuery !== null
      ? styleItems.filter((i) => i.name.toLowerCase().includes(styleQuery)).toSorted(startsFirst(styleQuery))
      : query === null
        ? []
        : all.filter((i) => i.name.toLowerCase().includes(query) && (trigger === "/" || !i.builtin)).toSorted(startsFirst(query))
  const waiting = asking && !data && !failed
  const open = asking && !dismissed && (items.length > 0 || waiting)
  const sel = Math.min(selected, Math.max(items.length - 1, 0))
  const command = text.trimStart().split(/\s/)[0] ?? ""
  const hint = !open && command.length > 1 ? all.find((i) => i.prefix + i.name === command) : undefined
  const pick = (i: SkillItem) => (i.run ? i.run() : setText(i.style ? `/${OUTPUT_STYLE} ${i.name}` : `${i.prefix}${i.name} `))

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (!open) return false
    if (e.key === "Escape") {
      e.preventDefault()
      setDismissed(true)
      return true
    }
    const enter = e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing
    const take = enter || (e.key === "Tab" && !e.shiftKey)
    if (!items.length) {
      if (take) e.preventDefault()
      return take
    }
    const move = (by: number) => {
      e.preventDefault()
      setSelected((sel + by + items.length) % items.length)
      return true
    }
    if (e.key === "ArrowDown") return move(1)
    if (e.key === "ArrowUp") return move(-1)
    if (take) {
      const item = items[sel]
      if (!item || (enter && (item.style ? styleArg === item.name : command === item.prefix + item.name))) return false
      e.preventDefault()
      pick(item)
      return true
    }
    return false
  }

  return { open, items, selected: sel, setSelected, loading: waiting, pick, onKeyDown, hint, styles: styleQuery !== null }
}

export function SkillMenu({ menu }: { menu: ReturnType<typeof useSkillMenu> }) {
  const list = useRef<HTMLDivElement>(null)
  const { selected } = menu
  const count = menu.items.length
  useEffect(() => {
    if (count > 0) list.current?.querySelectorAll("[role=option]")[selected]?.scrollIntoView({ block: "nearest" })
  }, [selected, count])
  if (!menu.open) return null
  return (
    <div
      ref={list}
      role="listbox"
      aria-label={menu.items.some((i) => i.style) ? "Output styles" : "Skills"}
      className="max-h-60 overflow-y-auto border-b border-line py-1"
    >
      {menu.items.map((i, n) => (
        <div
          key={i.prefix + i.name}
          role="option"
          aria-selected={n === menu.selected}
          data-selected={n === menu.selected || undefined}
          onMouseDown={(e) => {
            e.preventDefault()
            menu.pick(i)
          }}
          onMouseMove={() => n !== menu.selected && menu.setSelected(n)}
          title={i.description || undefined}
          className={clsx("flex cursor-pointer items-center gap-2 px-4 py-1 text-[12.5px]", n === menu.selected && "bg-white/5")}
        >
          {i.style ? (
            <Palette size={12} className="shrink-0 text-faint" />
          ) : i.builtin ? (
            <Layers size={12} className="shrink-0 text-faint" />
          ) : (
            <Sparkles size={12} className="shrink-0 text-faint" />
          )}
          <span className="shrink-0 font-mono text-fg">
            {!i.style && i.prefix}
            {i.name}
          </span>
          {i.style === "current" && <span className="shrink-0 rounded bg-white/10 px-1 text-[10.5px] text-muted">current</span>}
          {i.description && <span className="min-w-0 truncate text-faint">{i.description}</span>}
        </div>
      ))}
      {menu.loading && (
        <div className="flex items-center gap-2 px-4 py-1 text-[12px] text-faint">
          <Loader2 size={12} className="animate-spin" />
          {menu.styles ? "Loading output styles…" : "Loading skills…"}
        </div>
      )}
    </div>
  )
}

export function SkillHint({ item }: { item: SkillItem }) {
  return (
    <div className="flex items-center gap-2 border-b border-line px-4 py-1.5 text-[12px] text-faint">
      {item.builtin ? <Layers size={12} className="shrink-0" /> : <Sparkles size={12} className="shrink-0" />}
      <span className="shrink-0 font-mono text-muted">
        {item.prefix}
        {item.name} {item.args ?? "[arguments]"}
      </span>
      <span className="min-w-0 truncate" title={item.description || undefined}>
        {item.description || (item.prefix === "$" ? "Ask the agent to use this skill" : "Run this skill")}
      </span>
    </div>
  )
}
