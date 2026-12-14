import { useAtomValue } from "@effect/atom-react"
import { mutate, query } from "@huntaway/client"
import {
  ANSWER_FENCE,
  awaitsAnswer,
  EDITOR_FENCE,
  fileRefText,
  GUIDE_QUOTE_MAX,
  parseEditorFence,
  type GuideComment,
  type GuidePage,
  type LearningSubject,
} from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit, Predicate, Result } from "effect"
import { ArrowLeft, ArrowRight, BookOpen, Check, ChevronRight, CornerDownRight, Loader2, MessageCircleQuestion, RotateCcw, Trash2 } from "lucide-react"
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ComponentProps, type KeyboardEvent, type MouseEvent } from "react"
import ReactMarkdown, { type Components, type ExtraProps } from "react-markdown"
import remarkGfm from "remark-gfm"
import { exitError, useAction } from "../../../state/mutation"
import { navigate } from "../../../state/route"
import { diagramImage, renderMermaid, svgWidth } from "../../task/mermaid"
import { DocLink } from "../../task/thread/DocLink"
import { HighlightedCode } from "../../task/thread/HighlightedCode"
import { Markdown } from "../../task/thread/Markdown"
import { remarkTaskRefs, TASK_REF_TAG } from "../../task/thread/taskRefs"
import { TaskRef } from "../../task/thread/TaskRef"
import { Ago, Button, ErrorBox, errorText, IconButton, resultError, resultValue } from "../../ui"
import { guideRoute } from "../learning"
import { place, rangeIn, selected, squash, type Block } from "./anchors"
import { EditorBlock, GuideContext, useGuide, type Draft, type GuideContextValue } from "./EditorBlock"

const ASKED = "guide-asked"
const POINTED = "guide-asked-active"
const SLOT = "guide-slot"
const REST = "rest"

interface Pick {
  readonly x: number
  readonly y: number
  readonly block: number
  readonly quote: string
  readonly before: string
}

function blockAt(article: Element, node: Node): HTMLElement | null {
  const el = node instanceof Element ? node : node.parentElement
  return el === null || !article.contains(el) || el.closest("[data-no-ask]") !== null ? null : el.closest<HTMLElement>("[data-block]")
}

function rangeOf(blocks: ReadonlyArray<HTMLElement>, comment: GuideComment): Range | null {
  const quote = squash(comment.quote)
  if (quote === "" || comment.anchor.file !== undefined) return null
  const before = squash(comment.anchor.before ?? "")
  const texts = blocks.map((b) => squash(b.textContent ?? ""))
  const exact = before === "" ? -1 : texts.findIndex((t) => t.includes(before + quote))
  const block = blocks[exact >= 0 ? exact : texts.findIndex((t) => t.includes(quote))]
  return block === undefined ? null : rangeIn(block, comment.quote, comment.anchor.before)
}

function useAskedMarks(article: HTMLElement | null, comments: ReadonlyArray<GuideComment>, active: string | null) {
  const ranges = useRef(new Map<string, Range>())
  useEffect(() => {
    if (article === null || typeof Highlight === "undefined") return undefined
    const found = ranges.current
    const mark = () => {
      found.clear()
      const blocks = [...article.querySelectorAll<HTMLElement>("[data-block]")].filter((b) => !b.hasAttribute("data-no-ask"))
      for (const comment of comments) {
        const range = comment.resolved ? null : rangeOf(blocks, comment)
        if (range !== null) found.set(comment.id, range)
      }
      const pointed = active === null ? undefined : found.get(active)
      CSS.highlights.set(ASKED, new Highlight(...[...found.values()].filter((r) => r !== pointed)))
      CSS.highlights.set(POINTED, new Highlight(...(pointed === undefined ? [] : [pointed])))
    }
    mark()
    const next = { frame: 0 }
    const watcher = new MutationObserver(() => {
      cancelAnimationFrame(next.frame)
      next.frame = requestAnimationFrame(mark)
    })
    watcher.observe(article, { childList: true, subtree: true, characterData: true })
    return () => {
      watcher.disconnect()
      cancelAnimationFrame(next.frame)
      CSS.highlights.delete(ASKED)
      CSS.highlights.delete(POINTED)
      found.clear()
    }
  }, [article, comments, active])
  return ranges
}

export function GuideView({
  host,
  subject,
  page,
  onPage,
}: {
  host: string
  subject: LearningSubject
  page: string | undefined
  onPage: (path: string) => void
}) {
  const [frameEl, setFrameEl] = useState<HTMLElement | null>(null)
  const [width, setWidth] = useState<number | null>(null)
  useLayoutEffect(() => {
    if (frameEl === null) return undefined
    const watcher = new ResizeObserver(([entry]) => {
      if (entry) setWidth(entry.contentRect.width)
    })
    watcher.observe(frameEl)
    return () => watcher.disconnect()
  }, [frameEl])
  const narrow = width !== null && width < 760
  const result = useAtomValue(query("learning.guide", host, { id: subject.id }))
  const guide = resultValue(result)
  const failed = resultError(result)
  const pages = guide?.pages
  const at = pages?.findIndex((p) => p.path === page) ?? -1
  const current = pages?.[Math.max(at, 0)]
  const all = guide?.comments
  const comments = useMemo(
    () => (all ?? []).filter((c) => c.page === current?.path || (current !== undefined && current === pages?.[0] && !pages.some((p) => p.path === c.page))),
    [all, current, pages],
  )
  const waiting = useMemo(() => {
    const counts = new Map<string, number>()
    for (const c of all ?? []) if (awaitsAnswer(c)) counts.set(c.page, (counts.get(c.page) ?? 0) + 1)
    return counts
  }, [all])
  const docs = subject.guide

  if (guide === undefined || guide === null || pages === undefined || current === undefined)
    return (
      <div ref={setFrameEl} className="h-full overflow-y-auto">
        <div className="mx-auto max-w-xl space-y-3 p-8 text-[13px] text-muted narrow:p-4" data-testid="guide-empty">
          {failed !== null ? (
            <ErrorBox>{failed}</ErrorBox>
          ) : guide === undefined || guide === null ? (
            "Loading the guide…"
          ) : (
            <>
              <div className="flex items-center gap-2 text-[15px] font-semibold text-fg">
                <BookOpen size={16} /> No guide yet
              </div>
              <p>
                The subject&apos;s agent writes it first: it proposes an outline and objectives in the thread, you correct them, and it publishes the guide
                here. It&apos;s read on this tab, with the code it explains in editors you can explore and change, and you can ask about anything in it.
              </p>
              {docs !== null && (
                <p>
                  It refers to a Docs document:{" "}
                  <button className="text-accent hover:underline" onClick={() => navigate(guideRoute(subject.profile_id, docs))}>
                    {docs}
                  </button>
                </p>
              )}
            </>
          )}
        </div>
      </div>
    )

  const index = Math.max(at, 0)
  const before = pages[index - 1]
  const after = pages[index + 1]
  return (
    <div ref={setFrameEl} className="flex h-full min-h-0" data-testid="guide">
      {!narrow && (
        <aside className="w-60 shrink-0 overflow-y-auto border-r border-line bg-panel/40 p-3">
          <div className="mb-2 px-2 text-[11px] font-semibold tracking-wide text-faint uppercase">Guide</div>
          <nav aria-label="The guide's pages" className="space-y-0.5">
            {pages.map((p, i) => (
              <button
                key={p.path}
                type="button"
                aria-current={p.path === current.path ? "page" : undefined}
                onClick={() => onPage(p.path)}
                className={clsx(
                  "flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left text-[12.5px]",
                  p.path === current.path ? "bg-raised text-fg" : "text-muted hover:bg-white/[0.03] hover:text-fg",
                )}
              >
                <span className="mt-px w-4 shrink-0 text-right font-mono text-[11px] text-faint">{i + 1}</span>
                <span className="min-w-0 flex-1">{p.title}</span>
                {(waiting.get(p.path) ?? 0) > 0 && (
                  <span className="mt-1.5 h-1.5 w-1.5 shrink-0 animate-pulse-dot rounded-full bg-accent" title="A question here waits for its answer" />
                )}
              </button>
            ))}
          </nav>
          {docs !== null && (
            <button
              className="mt-4 flex items-center gap-1.5 px-2 text-[12px] text-faint hover:text-accent"
              title="The Docs document this subject refers to"
              onClick={() => navigate(guideRoute(subject.profile_id, docs))}
            >
              <BookOpen size={12} /> Docs: {docs}
            </button>
          )}
        </aside>
      )}
      <div key={current.path} className="min-w-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-[880px] px-8 py-8 narrow:px-3 narrow:py-4">
          {narrow && pages.length > 1 && (
            <select
              aria-label="The guide's pages"
              value={current.path}
              onChange={(e) => onPage(e.target.value)}
              className="mb-4 w-full rounded-md border border-line bg-panel px-2 py-2 text-[13px] text-fg"
            >
              {pages.map((p, i) => (
                <option key={p.path} value={p.path}>
                  {i + 1}. {p.title}
                </option>
              ))}
            </select>
          )}
          <PageView host={host} subject={subject} page={current} comments={comments} />
          <div className="mt-6 flex items-stretch gap-3">
            {before !== undefined && (
              <button
                type="button"
                onClick={() => onPage(before.path)}
                className="flex min-w-0 flex-1 items-center gap-2 rounded-lg border border-line px-3 py-2.5 text-left text-[12.5px] text-muted hover:border-line-strong hover:text-fg"
              >
                <ArrowLeft size={14} className="shrink-0" />
                <span className="min-w-0 truncate">{before.title}</span>
              </button>
            )}
            {after !== undefined && (
              <button
                type="button"
                onClick={() => onPage(after.path)}
                className="flex min-w-0 flex-1 items-center justify-end gap-2 rounded-lg border border-line px-3 py-2.5 text-right text-[12.5px] text-muted hover:border-line-strong hover:text-fg"
              >
                <span className="min-w-0 truncate">{after.title}</span>
                <ArrowRight size={14} className="shrink-0" />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  )
}

function PageView({ host, subject, page, comments }: { host: string; subject: LearningSubject; page: GuidePage; comments: ReadonlyArray<GuideComment> }) {
  const [article, setArticle] = useState<HTMLElement | null>(null)
  const [draft, setDraft] = useState<Draft | null>(null)
  const [active, setActive] = useState<string | null>(null)
  const [pick, setPick] = useState<Pick | null>(null)
  const canAsk = subject.task_id !== null
  const at = useMemo(() => ({ host, subject: subject.id }), [host, subject.id])
  const value = useMemo<GuideContextValue>(
    () => ({ at, page: page.path, comments, canAsk, draft, setDraft, active, setActive }),
    [at, page.path, comments, canAsk, draft, active],
  )
  const ranges = useAskedMarks(article, comments, active)

  const read = useCallback(() => {
    const selection = window.getSelection()
    if (article === null || selection === null || selection.isCollapsed || selection.rangeCount === 0 || !canAsk) return setPick(null)
    const range = selection.getRangeAt(0)
    const block = blockAt(article, range.startContainer)
    const found = block === null ? null : selected(block, range)
    if (block === null || found === null) return setPick(null)
    const rects = range.getClientRects()
    const end = rects[rects.length - 1] ?? range.getBoundingClientRect()
    const frame = article.getBoundingClientRect()
    return setPick({
      x: Math.min(Math.max(end.right - frame.left, 0), frame.width - 150),
      y: end.bottom - frame.top + 6,
      block: Number(block.dataset["block"]),
      quote: found.quote.slice(0, GUIDE_QUOTE_MAX),
      before: found.before,
    })
  }, [article, canAsk])

  useEffect(() => {
    const changed = () => window.getSelection()?.isCollapsed !== false && setPick(null)
    document.addEventListener("selectionchange", changed)
    return () => document.removeEventListener("selectionchange", changed)
  }, [])

  const onClick = (e: MouseEvent) => {
    if (window.getSelection()?.isCollapsed === false) return
    const caret = document.caretPositionFromPoint?.(e.clientX, e.clientY)
    if (caret == null) return
    for (const [id, range] of ranges.current) {
      if (!range.isPointInRange(caret.offsetNode, caret.offset)) continue
      setActive(id)
      article?.querySelector(`[data-comment="${id}"]`)?.scrollIntoView({ block: "nearest", behavior: "smooth" })
      return
    }
  }

  return (
    <GuideContext.Provider value={value}>
      <article ref={setArticle} className="relative" onMouseUp={read} onKeyUp={read} onClick={onClick} data-testid="guide-page">
        <GuideMarkdown text={page.content} comments={comments} />
        {pick !== null && (
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              setDraft({ block: pick.block, quote: pick.quote, before: pick.before })
              setPick(null)
              window.getSelection()?.removeAllRanges()
            }}
            style={{ left: pick.x, top: pick.y }}
            className="absolute z-10 flex items-center gap-1.5 rounded-md border border-accent/50 bg-raised px-2.5 py-1.5 text-[12px] font-medium text-fg shadow-lg hover:border-accent"
          >
            <MessageCircleQuestion size={13} className="text-accent" /> Ask about this
          </button>
        )}
        <div className="mt-8 flex items-center gap-3 border-t border-line pt-4 text-[12px] text-faint">
          {canAsk ? (
            <>
              <Button size="sm" variant="ghost" onClick={() => setDraft({ block: null, quote: "" })}>
                <MessageCircleQuestion size={12} /> Ask about this page
              </Button>
              <span>Or select some of its text to ask about that.</span>
            </>
          ) : (
            <span>Its thread was deleted, so there is no agent to ask.</span>
          )}
          <span className="ml-auto">
            Written <Ago at={page.updated_at} />
          </span>
        </div>
      </article>
    </GuideContext.Provider>
  )
}

interface PageNode {
  readonly type: string
  readonly tagName?: string
  readonly value?: string
  properties?: Readonly<Record<string, unknown>>
  children?: Array<PageNode>
  readonly data?: { readonly meta?: unknown }
}

const isNode = (x: unknown): x is PageNode => Predicate.isReadonlyObject(x) && typeof x["type"] === "string"
const textOf = (node: PageNode): string => (node.type === "text" ? (node.value ?? "") : (node.children ?? []).map(textOf).join(""))

function fenceOf(pre: PageNode | undefined) {
  const code = pre?.children?.[0]
  if (pre?.tagName !== "pre" || code?.tagName !== "code") return null
  const classes: unknown = code.properties?.["className"]
  const cls = (Array.isArray(classes) ? classes : []).find((c): c is string => typeof c === "string" && c.startsWith("language-"))
  const meta: unknown = code.data?.meta
  return { lang: cls === undefined ? null : cls.slice(9), meta: typeof meta === "string" ? meta : "", text: textOf(code).replace(/\n$/, "") }
}

const editorFile = (node: PageNode): string | null => {
  const fence = fenceOf(node)
  if (fence?.lang !== EDITOR_FENCE) return null
  const read = parseEditorFence(fence.meta)
  return Result.isSuccess(read) ? fileRefText(read.success.file) : null
}

const slot = (block: string, comments: ReadonlyArray<GuideComment>): PageNode => ({
  type: "element",
  tagName: SLOT,
  properties: { block, ids: comments.map((c) => c.id).join(" ") },
  children: [],
})

const withSlots = (options: { readonly comments: ReadonlyArray<GuideComment> }) => (tree: PageNode) => {
  const elements = (tree.children ?? []).filter((c) => c.type === "element")
  const blocks: ReadonlyArray<Block> = elements.map((el) => ({ text: textOf(el), file: editorFile(el) }))
  const { byBlock, rest } = place(blocks, options.comments)
  const out: Array<PageNode> = []
  let n = 0
  for (const child of tree.children ?? []) {
    out.push(child)
    if (child.type !== "element") continue
    child.properties = { ...child.properties, dataBlock: String(n) }
    out.push(slot(String(n), byBlock.get(n) ?? []))
    n++
  }
  out.push(slot(REST, rest))
  tree.children = out
}

function Slot({ block, ids }: { block?: string; ids?: string }) {
  const { comments, draft } = useGuide()
  const wanted = new Set((ids ?? "").split(" ").filter(Boolean))
  const mine = comments.filter((c) => wanted.has(c.id))
  const writing = draft !== null && (block === REST ? draft.block === null : String(draft.block) === block)
  if (mine.length === 0 && !writing) return null
  return (
    <div data-no-ask>
      {block === REST && mine.length > 0 && (
        <div className="not-prose mt-8 mb-1 text-[11px] font-semibold tracking-wide text-faint uppercase">Asked on this page</div>
      )}
      {mine.map((c) => (
        <CommentThread key={c.id} comment={c} />
      ))}
      {writing && <AskBox draft={draft} />}
    </div>
  )
}

function Answer({ text, block }: { text: string; block: string | undefined }) {
  const [open, setOpen] = useState(false)
  return (
    <div className="not-prose my-3 rounded-lg border border-line bg-white/[0.02]" data-block={block}>
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="flex w-full items-center gap-1.5 px-3 py-2 text-left text-[13px] text-muted hover:text-fg"
      >
        <ChevronRight size={13} className={clsx("transition-transform", open && "rotate-90")} />
        {open ? "The answer" : "Show the answer"}
      </button>
      {open && (
        <div className="border-t border-line px-3 py-2.5 text-[13.5px]">
          <Markdown text={text} code />
        </div>
      )}
    </div>
  )
}

function Diagram({ source, block }: { source: string; block: string | undefined }) {
  const [drawn, setDrawn] = useState<{ readonly source: string; readonly svg: string | null; readonly error: string | null } | null>(null)
  useEffect(() => {
    let live = true
    renderMermaid(source).then(
      (svg) => live && setDrawn({ source, svg, error: null }),
      (e: unknown) => live && setDrawn({ source, svg: null, error: errorText(e) }),
    )
    return () => {
      live = false
    }
  }, [source])
  const now = drawn?.source === source ? drawn : null
  if (now?.svg != null) {
    const width = svgWidth(now.svg)
    return (
      <div className="not-prose my-4 overflow-x-auto" data-block={block} data-no-ask>
        <img src={diagramImage(now.svg)} alt="Diagram" style={{ width: "100%", maxWidth: width === null ? undefined : `${width}px` }} />
      </div>
    )
  }
  return (
    <div className="not-prose my-3" data-block={block} data-no-ask>
      {now?.error != null && <div className="mb-1 text-[12px] text-amber-300">The diagram couldn&apos;t be drawn: {now.error}</div>}
      <HighlightedCode text={source} lang={null} />
    </div>
  )
}

const components: Components = Object.assign(
  {
    a: DocLink,
    img: ({ src, alt }: { src?: unknown; alt?: string | undefined }) => {
      const href = typeof src === "string" ? src : undefined
      return (
        <a href={href} target="_blank" rel="noreferrer">
          {alt || href}
        </a>
      )
    },
    pre: ({ node, children }: ComponentProps<"pre"> & ExtraProps) => {
      const pre = isNode(node) ? node : undefined
      const fence = fenceOf(pre)
      const numbered: unknown = pre?.properties?.["dataBlock"]
      const block = typeof numbered === "string" ? numbered : undefined
      if (fence === null) return <pre data-block={block}>{children}</pre>
      if (fence.lang === EDITOR_FENCE) return <EditorBlock meta={fence.meta} block={block === undefined ? null : Number(block)} />
      if (fence.lang === ANSWER_FENCE) return <Answer text={fence.text} block={block} />
      if (fence.lang === "mermaid") return <Diagram source={fence.text} block={block} />
      return (
        <div className="not-prose my-3" data-block={block}>
          <HighlightedCode text={fence.text} lang={fence.lang} />
        </div>
      )
    },
  },
  { [TASK_REF_TAG]: TaskRef, [SLOT]: Slot },
)

const remark = [remarkGfm, remarkTaskRefs]

const GuideMarkdown = memo(function GuideMarkdown({ text, comments }: { text: string; comments: ReadonlyArray<GuideComment> }) {
  const rehype = useMemo(() => [[withSlots, { comments }] as [typeof withSlots, { comments: ReadonlyArray<GuideComment> }]], [comments])
  return (
    <div className="prose-chat guide-prose">
      <ReactMarkdown remarkPlugins={remark} rehypePlugins={rehype} components={components}>
        {text}
      </ReactMarkdown>
    </div>
  )
})

const brief = (text: string, max = 140) => {
  const line = text.replace(/\s+/g, " ").trim()
  return line.length > max ? `${line.slice(0, max - 1)}…` : line
}

const placeOf = (anchor: GuideComment["anchor"] | Draft): string | null => {
  if (anchor.file === undefined) return null
  const lines =
    anchor.start === undefined ? "" : anchor.end === undefined || anchor.end === anchor.start ? `:${anchor.start}` : `:${anchor.start}-${anchor.end}`
  return `${fileRefText(anchor.file)}${lines}`
}

function Quote({ quote, where }: { quote: string; where: string | null }) {
  if (quote === "" && where === null) return null
  return (
    <div className="mb-2 border-l-2 border-accent/50 pl-2 text-[12px] text-muted">
      {where !== null && <div className="font-mono text-[11px] text-faint">{where}</div>}
      {quote !== "" && <div className={clsx(where !== null && "font-mono text-[11.5px]")}>{brief(quote)}</div>}
    </div>
  )
}

function Box({
  placeholder,
  action,
  start = "",
  busy,
  error,
  onSend,
  onCancel,
}: {
  placeholder: string
  action: string
  start?: string | undefined
  busy: boolean
  error: string | null
  onSend: (text: string) => void
  onCancel: () => void
}) {
  const [text, setText] = useState(start)
  const ready = text.trim() !== "" && !busy
  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && ready) onSend(text)
    else if (e.key === "Escape") onCancel()
  }
  return (
    <div className="space-y-2">
      <textarea
        autoFocus
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={onKey}
        placeholder={placeholder}
        rows={3}
        className="w-full resize-y rounded-md border border-line bg-bg px-2.5 py-2 text-[13px] text-fg outline-none placeholder:text-faint focus:border-accent/60"
      />
      {error !== null && <div className="text-[12px] text-red-400">{error}</div>}
      <div className="flex items-center gap-2">
        <Button size="sm" variant="primary" disabled={!ready} onClick={() => onSend(text)}>
          {busy && <Loader2 size={12} className="animate-spin" />} {action}
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <span className="ml-auto text-[11px] text-faint">Ctrl+Enter</span>
      </div>
    </div>
  )
}

function AskBox({ draft }: { draft: Draft }) {
  const { at, page, setDraft } = useGuide()
  const [state, run] = useAction()
  const [error, setError] = useState<string | null>(null)
  const send = (text: string) => {
    setError(null)
    const anchor = {
      ...(draft.before ? { before: draft.before } : {}),
      ...(draft.file !== undefined ? { file: draft.file } : {}),
      ...(draft.start !== undefined ? { start: draft.start } : {}),
      ...(draft.end !== undefined ? { end: draft.end } : {}),
    }
    void run(mutate("learning.ask", at.host, { id: at.subject, question: { page, quote: draft.quote, anchor, text } })).then((exit) => {
      if (Exit.isSuccess(exit)) setDraft(null)
      else setError(exitError(exit) ?? "The question wasn't sent")
    })
  }
  return (
    <div className="not-prose my-3 rounded-lg border border-accent/40 bg-panel p-3" data-no-ask data-testid="guide-ask">
      <div className="mb-2 flex items-center gap-1.5 text-[12px] font-medium text-fg">
        <MessageCircleQuestion size={13} className="text-accent" /> Ask about this
      </div>
      <Quote quote={draft.quote} where={placeOf(draft)} />
      <Box
        placeholder="What do you want explained? The subject's agent answers here."
        action="Ask"
        start={draft.text}
        busy={state.busy}
        error={error}
        onSend={send}
        onCancel={() => setDraft(null)}
      />
    </div>
  )
}

function CommentThread({ comment }: { comment: GuideComment }) {
  const { at, canAsk, active, setActive } = useGuide()
  const [state, run] = useAction()
  const [open, setOpen] = useState(!comment.resolved)
  const [replying, setReplying] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const waiting = awaitsAnswer(comment)
  const [first] = comment.messages
  const act = <A, E>(effect: Parameters<typeof run<A, E>>[0], then?: () => void) => {
    setError(null)
    void run(effect).then((exit) => {
      if (Exit.isSuccess(exit)) then?.()
      else setError(exitError(exit) ?? "That didn't work")
    })
  }
  if (comment.resolved && !open)
    return (
      <button
        type="button"
        onClick={() => setOpen(true)}
        data-no-ask
        className="not-prose my-2 flex w-full items-center gap-1.5 rounded-md px-2 py-1 text-left text-[12px] text-faint hover:bg-white/[0.03] hover:text-muted"
      >
        <ChevronRight size={12} className="shrink-0" />
        <Check size={12} className="shrink-0 text-emerald-400" />
        <span className="shrink-0 font-mono">C{comment.number}</span>
        <span className="truncate">{brief(first?.text ?? "", 100)}</span>
      </button>
    )
  return (
    <div
      className={clsx("not-prose my-3 rounded-lg border bg-panel p-3", active === comment.id ? "border-accent/60" : "border-line")}
      data-no-ask
      data-comment={comment.id}
      aria-label={`Question C${comment.number}`}
      onMouseEnter={() => setActive(comment.id)}
      onMouseLeave={() => setActive(null)}
    >
      <div className="mb-2 flex items-center gap-1.5 text-[11.5px] text-faint">
        <MessageCircleQuestion size={13} className="text-accent" />
        <span className="font-mono text-muted">C{comment.number}</span>
        {comment.resolved ? <span className="text-emerald-300">· resolved</span> : waiting ? <span>· waiting for the answer</span> : <span>· answered</span>}
        <span className="ml-auto flex items-center gap-0.5">
          <IconButton
            className="h-6 w-6"
            title={comment.resolved ? "Open it again" : "Resolve: fold it away"}
            onClick={() =>
              act(mutate("learning.resolve", at.host, { id: comment.id, resolved: !comment.resolved }), comment.resolved ? undefined : () => setOpen(false))
            }
          >
            {comment.resolved ? <RotateCcw size={12} /> : <Check size={13} />}
          </IconButton>
          <IconButton className="h-6 w-6" title="Delete the question" onClick={() => act(mutate("learning.removeComment", at.host, { id: comment.id }))}>
            <Trash2 size={12} />
          </IconButton>
        </span>
      </div>
      <Quote quote={comment.quote} where={placeOf(comment.anchor)} />
      <div className="space-y-2.5">
        {comment.messages.map((m) =>
          m.by === "user" ? (
            <div key={m.at} className="text-[13px] whitespace-pre-wrap text-fg">
              {m.text}
            </div>
          ) : (
            <div key={m.at} className="flex gap-2 rounded-md bg-white/[0.03] px-2.5 py-2 text-[13px]" data-testid="guide-answer">
              <CornerDownRight size={13} className="mt-1 shrink-0 text-accent" />
              <div className="min-w-0 flex-1">
                <Markdown text={m.text} code />
                <div className="mt-1 text-[11px] text-faint">
                  Answered <Ago at={m.at} />
                </div>
              </div>
            </div>
          ),
        )}
        {waiting && (
          <div className="flex items-center gap-1.5 text-[12px] text-muted">
            <Loader2 size={12} className="animate-spin" /> The subject&apos;s agent is answering…
          </div>
        )}
      </div>
      {error !== null && <div className="mt-2 text-[12px] text-red-400">{error}</div>}
      {canAsk &&
        (replying ? (
          <div className="mt-3">
            <Box
              placeholder="Say more, or ask again"
              action="Reply"
              busy={state.busy}
              error={null}
              onSend={(text) => act(mutate("learning.reply", at.host, { id: comment.id, text }), () => setReplying(false))}
              onCancel={() => setReplying(false)}
            />
          </div>
        ) : (
          <button type="button" className="mt-2 text-[12px] text-faint hover:text-accent" onClick={() => setReplying(true)}>
            Reply…
          </button>
        ))}
    </div>
  )
}
