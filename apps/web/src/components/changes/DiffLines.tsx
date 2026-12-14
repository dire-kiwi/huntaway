import { clsx } from "clsx"
import { MessageSquare, MessageSquarePlus } from "lucide-react"
import {
  createContext,
  Fragment,
  memo,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
  type RefObject,
} from "react"
import { after } from "../../state/timers"
import { Button } from "../ui"
import type { DiffLine, FileDiff } from "./diffs"
import { runStyle, useHighlight, type Run } from "./highlight"
import {
  dropDraft,
  isUnder,
  lineRange,
  removeComments,
  saveDraft,
  setDraftNote,
  type CommentDraft,
  type CommentLines,
  type CommentSource,
  type LineComment,
  type Review,
} from "./lineComments"

export type Layout = "unified" | "split"
export interface DiffRow {
  hunk: number
  line: number
}
export const diffRows = (f: FileDiff): DiffRow[] => f.hunks.flatMap((h, hunk) => [{ hunk, line: -1 }, ...h.lines.map((_, line) => ({ hunk, line }))])
export type PickHow = "down" | "shift" | "enter"

export interface CommentsApi {
  hostId: string
  taskId: string
  review: Review
  focus: { id: string } | null
  open: (lines: CommentLines | null) => void
  edit: (commentId: string) => void
  done: () => void
  pickOwner: object | null
  pick: (owner: object, comment: (() => void) | null) => void
}
export const CommentsContext = createContext<CommentsApi | null>(null)

const LINE_BG = { "+": "bg-emerald-500/[0.09]", "-": "bg-red-500/[0.09]", " ": "" }
const LINE_FG = { "+": "text-emerald-300", "-": "text-red-300", " ": "text-[#b4b4c4]" }
const MARK_FG = { "+": "text-emerald-400", "-": "text-red-400", " ": "text-faint" }

type SplitRow = { head: number } | { left: number | null; right: number | null }

function splitRows(file: FileDiff, rows: DiffRow[]): SplitRow[] {
  const out: SplitRow[] = []
  let [dels, adds]: [number[], number[]] = [[], []]
  const flush = () => {
    for (let k = 0; k < Math.max(dels.length, adds.length); k++) out.push({ left: dels[k] ?? null, right: adds[k] ?? null })
    dels = []
    adds = []
  }
  rows.forEach((r, i) => {
    if (r.line < 0) {
      flush()
      out.push({ head: i })
      return
    }
    const kind = file.hunks[r.hunk]?.lines[r.line]?.kind ?? " "
    if (kind === " ") {
      flush()
      out.push({ left: i, right: i })
    } else if (kind === "-") {
      if (adds.length) flush()
      dels.push(i)
    } else adds.push(i)
  })
  flush()
  return out
}

function useSeen(ref: RefObject<HTMLElement | null>) {
  const [seen, setSeen] = useState(false)
  useEffect(() => {
    const el = ref.current
    if (seen || !el) return undefined
    if (typeof IntersectionObserver === "undefined") return after(0, () => setSeen(true))
    const io = new IntersectionObserver((es) => es.some((e) => e.isIntersecting) && setSeen(true), { rootMargin: "300px 0px" })
    io.observe(el)
    return () => io.disconnect()
  }, [ref, seen])
  return seen
}

export function DiffLines({
  file,
  layout,
  source,
  chosen = null,
  pick = null,
  onLine,
  onComment,
}: {
  file: FileDiff
  layout: Layout
  source?: CommentSource | undefined
  chosen?: ReadonlySet<number> | null
  pick?: "numbers" | null
  onLine?: (i: number, how: PickHow) => void
  onComment?: (i: number) => void
}) {
  const ref = useRef<HTMLDivElement>(null)
  const runs = useHighlight(file, useSeen(ref))
  const rows = useMemo(() => diffRows(file), [file])
  const split = layout === "split"
  const pairs = useMemo(() => (split ? splitRows(file, rows) : null), [split, file, rows])
  const width = String(Math.max(...file.hunks.map((h) => Math.max(h.oldStart + h.oldCount, h.newStart + h.newCount)))).length
  const cb = useRef({ onLine, onComment })
  useLayoutEffect(() => {
    cb.current = { onLine, onComment }
  })
  const handlers = useMemo<Handlers>(() => ({ line: (i, how) => cb.current.onLine?.(i, how), comment: (i) => cb.current.onComment?.(i) }), [])
  const commentable = !!source && !!onComment
  const button = useRef<HTMLButtonElement>(null)
  const hovered = useRef(-1)
  const onOver = (e: ReactMouseEvent) => {
    const b = button.current
    if (!b || !(e.target instanceof Element) || b.contains(e.target)) return
    const cell = e.target.closest<HTMLElement>("[data-line]")
    if (!cell) {
      b.style.display = "none"
      return
    }
    hovered.current = Number(cell.dataset["i"] ?? -1)
    b.style.top = `${cell.offsetTop}px`
    b.style.left = `calc(${cell.offsetLeft}px + ${cell.dataset.line === "both" ? 2 * width + 3 : width + 1}ch)`
    b.style.display = "flex"
  }

  const api = useContext(CommentsContext)
  const under = useMemo(() => {
    const m = new Map<number, (LineComment | CommentDraft)[]>()
    if (!api || !source) return m
    const editing = new Set(api.review.drafts.map((d) => d.of))
    const items = [...api.review.comments.filter((c) => !editing.has(c.id)), ...api.review.drafts].filter((c) => c.where === source.key && c.path === file.path)
    for (const c of items) {
      const i = rows.findIndex((r) => {
        const l = r.line >= 0 ? file.hunks[r.hunk]?.lines[r.line] : undefined
        return !!l && isUnder(c, source.key, file.path, l)
      })
      if (i >= 0) m.set(i, [...(m.get(i) ?? []), c])
    }
    return m
  }, [api, source, file, rows])
  const boxes = (i: number | null) => (i !== null && under.get(i)?.map((c) => <CommentBox key={c.id} c={c} wide={!split} />)) || null

  const line = (i: number): DiffLine | null => {
    const r = rows[i]
    return r && r.line >= 0 ? (file.hunks[r.hunk]?.lines[r.line] ?? null) : null
  }
  const cell = (i: number | null, nums: "both" | "old" | "new") => {
    const l = i === null ? null : line(i)
    const r = i === null ? undefined : rows[i]
    return (
      <Cell
        key={`${nums}${i}`}
        i={i ?? -1}
        line={l}
        runs={l && r ? runs?.[r.hunk]?.[r.line] : undefined}
        nums={nums}
        width={width}
        on={i !== null && !!chosen?.has(i)}
        pick={pick}
        split={split}
        h={handlers}
      />
    )
  }
  const head = (i: number) => {
    const h = file.hunks[rows[i]?.hunk ?? -1]
    return (
      h && (
        <div key={`h${i}`} data-i={i} className="flex items-center gap-2 bg-accent/[0.06] px-1.5 text-accent/90">
          <span className={clsx("whitespace-pre", split && "min-w-0 truncate")}>
            @@ -{h.oldStart},{h.oldCount} +{h.newStart},{h.newCount} @@<span className="text-faint">{h.heading}</span>
          </span>
        </div>
      )
    )
  }

  return (
    <div
      ref={ref}
      data-diff={file.path}
      onMouseOver={commentable ? onOver : undefined}
      onMouseLeave={() => {
        if (button.current) button.current.style.display = "none"
      }}
      className={clsx("relative", split ? "w-full" : "w-max min-w-full")}
    >
      {commentable && (
        <button
          ref={button}
          tabIndex={-1}
          title="Comment for the agent (n)"
          onMouseDown={(e) => {
            e.preventDefault()
            e.stopPropagation()
          }}
          onClick={() => hovered.current >= 0 && handlers.comment(hovered.current)}
          style={{ display: "none" }}
          className="absolute z-[1] h-[18px] w-4 items-center justify-center rounded bg-accent-strong text-white hover:bg-accent"
        >
          <MessageSquarePlus size={12} />
        </button>
      )}
      {pairs
        ? pairs.map((p) =>
            "head" in p ? (
              head(p.head)
            ) : (
              <Fragment key={`${p.left}:${p.right}`}>
                <div className="flex">
                  {cell(p.left, "old")}
                  {cell(p.right, "new")}
                </div>
                {boxes(p.left)}
                {p.right !== p.left && boxes(p.right)}
              </Fragment>
            ),
          )
        : rows.map((r, i) =>
            r.line < 0 ? (
              head(i)
            ) : (
              <Fragment key={`${r.hunk}:${r.line}`}>
                {cell(i, "both")}
                {boxes(i)}
              </Fragment>
            ),
          )}
    </div>
  )
}

interface Handlers {
  line: (i: number, how: PickHow) => void
  comment: (i: number) => void
}

const Cell = memo(function Cell({
  i,
  line: l,
  runs,
  nums,
  width,
  on,
  pick,
  split,
  h,
}: {
  i: number
  line: DiffLine | null
  runs?: Run[] | undefined
  nums: "both" | "old" | "new"
  width: number
  on: boolean
  pick: "numbers" | null
  split: boolean
  h: Handlers
}) {
  if (!l) return <div className={clsx("bg-white/[0.015]", split && "w-1/2 border-r border-line/50 last:border-r-0")} />
  const down = (e: ReactMouseEvent) => {
    if (e.button !== 0) return
    e.preventDefault()
    h.line(i, e.shiftKey ? "shift" : "down")
  }
  const num = (n: number | undefined, w: number) => (
    <span
      onMouseDown={pick === "numbers" ? down : undefined}
      className={clsx("shrink-0 pr-[1ch] text-right text-faint/70 select-none", pick === "numbers" && "cursor-pointer hover:text-muted")}
      style={{ width: `${w}ch` }}
    >
      {n ?? ""}
    </span>
  )
  return (
    <div
      data-i={i}
      data-line={nums}
      onMouseEnter={pick ? () => h.line(i, "enter") : undefined}
      className={clsx(
        "flex",
        split ? "w-1/2 min-w-0 border-r border-line/50 last:border-r-0" : "whitespace-pre",
        on ? "bg-accent/30 text-fg" : LINE_BG[l.kind],
        !runs && !on && LINE_FG[l.kind],
      )}
    >
      {nums !== "new" && num(l.kind === "+" ? undefined : l.old, nums === "both" ? width + 2 : width + 1)}
      {nums !== "old" && num(l.kind === "-" ? undefined : l.new, width + 1)}
      <span className={clsx("w-[2ch] shrink-0 text-center select-none", MARK_FG[l.kind])}>{l.kind}</span>
      <span className={clsx("pr-3 [tab-size:4]", split && "min-w-0 flex-1 whitespace-pre-wrap wrap-anywhere")} style={runs && !on ? runStyle(0) : undefined}>
        <Code text={l.text} runs={runs} />
        {l.noEol && <span className="ml-2 text-faint select-none">⏎̸ no newline at end</span>}
      </span>
    </div>
  )
})

const Code = memo(function Code({ text, runs }: { text: string; runs?: Run[] | undefined }) {
  if (!text) return <> </>
  if (!runs) return <>{text}</>
  const out: ReactNode[] = []
  let at = 0
  for (const [n, s] of runs) {
    const t = text.slice(at, at + n)
    out.push(
      s === 0 ? (
        t
      ) : (
        <span key={at} style={runStyle(s)}>
          {t}
        </span>
      ),
    )
    at += n
  }
  if (at < text.length) out.push(<span key="rest">{text.slice(at)}</span>)
  return <>{out}</>
})

function CommentBox({ c, wide }: { c: LineComment | CommentDraft; wide: boolean }) {
  const api = useContext(CommentsContext)
  if (!api) return null
  const draft = api.review.drafts.find((d) => d.id === c.id)
  return (
    <div data-comment={draft?.of ?? c.id} className={clsx("px-2 py-1 font-sans", wide && "sticky left-0 w-[100cqw]")}>
      {draft ? <Draft d={draft} api={api} /> : <Added c={c} api={api} />}
    </div>
  )
}

function Added({ c, api }: { c: LineComment; api: CommentsApi }) {
  return (
    <div className="max-w-2xl rounded-md border border-line-strong bg-panel-2 px-2.5 py-1.5">
      <div className="flex items-center gap-1.5 text-[11px] text-faint">
        <MessageSquare size={11} className="text-accent" />
        <span>Comment for the agent on {lineRange(c)}, not sent yet</span>
        <span className="ml-auto flex gap-2">
          <button tabIndex={-1} onMouseDown={(e) => e.preventDefault()} onClick={() => api.edit(c.id)} className="hover:text-fg">
            Edit
          </button>
          <button
            tabIndex={-1}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => removeComments(api.hostId, api.taskId, [c.id])}
            className="hover:text-red-300"
          >
            Delete
          </button>
        </span>
      </div>
      <div className="mt-0.5 text-[12.5px] break-words whitespace-pre-wrap text-fg">{c.note}</div>
    </div>
  )
}

function Draft({ d, api }: { d: CommentDraft; api: CommentsApi }) {
  const ref = useRef<HTMLTextAreaElement>(null)
  const { hostId: h, taskId: t } = api
  useLayoutEffect(() => {
    if (api.focus?.id === d.id) ref.current?.focus()
  }, [api.focus, d.id])
  const save = () => saveDraft(h, t, d.id) && api.done()
  const cancel = () => {
    dropDraft(h, t, d.id)
    api.done()
  }
  return (
    <div className="max-w-2xl rounded-md border border-accent/45 bg-panel-2 p-2" data-draft={d.note.trim() ? "" : undefined}>
      <div className="mb-1 flex items-center gap-1.5 text-[11px] text-faint">
        <MessageSquarePlus size={11} className="text-accent" />
        {d.of ? "Change the comment on" : "Comment for the agent on"} {lineRange(d)}
      </div>
      <textarea
        ref={ref}
        value={d.note}
        rows={3}
        placeholder="What should the agent know or change here?"
        onChange={(e) => setDraftNote(h, t, d.id, e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault()
            save()
          } else if (e.key === "Escape") {
            e.preventDefault()
            if (!d.note.trim() && !d.of) cancel()
            else api.done()
          }
        }}
        className="block w-full resize-y rounded border border-line-strong bg-bg px-2 py-1.5 text-[12.5px] leading-[18px] text-fg outline-none placeholder:text-faint focus:border-accent/60"
      />
      <div className="mt-1.5 flex items-center gap-2">
        <span className="mr-auto text-[11px] text-faint">Enter to {d.of ? "save" : "add"} · Shift+Enter for a new line · Esc to leave it</span>
        <Button size="sm" onMouseDown={(e) => e.preventDefault()} onClick={cancel}>
          {d.of ? "Cancel" : "Discard"}
        </Button>
        <Button size="sm" variant="primary" disabled={!d.note.trim()} onMouseDown={(e) => e.preventDefault()} onClick={save}>
          {d.of ? "Save" : "Add comment"}
        </Button>
      </div>
    </div>
  )
}
