// HE-137: a subject's guide, read on the board (docs/plan/16-learning.md, "The guide on the web"): its pages listed
// beside the one being read, the page with its editors (`EditorBlock.tsx`), and the questions asked on it under the
// passages they're about (`Thread.tsx`). Selecting some of its text offers to ask about it; the subject's agent
// answers under the passage.
import { useAtomValue } from "@effect/atom-react"
import { query } from "@huntaway/client"
import { awaitsAnswer, GUIDE_QUOTE_MAX, type GuideComment, type GuidePage, type LearningSubject } from "@huntaway/contracts"
import { clsx } from "clsx"
import { ArrowLeft, ArrowRight, BookOpen, MessageCircleQuestion } from "lucide-react"
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent } from "react"
import { navigate } from "../../../state/route"
import { Ago, Button, ErrorBox, resultError, resultValue } from "../../ui"
import { guideRoute } from "../learning"
import { rangeIn, selected, squash } from "./anchors"
import { GuideContext, type Draft, type GuideContextValue } from "./context"
import { GuideMarkdown } from "./GuideMarkdown"

/** The marks over the passages asked about (index.css, `::highlight`). */
const ASKED = "guide-asked"
const POINTED = "guide-asked-active"

/** What is selected in the page, to ask about: where the offer to ask goes, and what it would ask of. */
interface Pick {
  readonly x: number
  readonly y: number
  readonly block: number
  readonly quote: string
  readonly before: string
}

/** The block of the page a node is in, if it's one whose text can be asked about. */
function blockAt(article: Element, node: Node): HTMLElement | null {
  const el = node instanceof Element ? node : node.parentElement
  if (el === null || !article.contains(el) || el.closest("[data-no-ask]") !== null) return null
  return el.closest<HTMLElement>("[data-block]")
}

/** The block a question's passage is in now, and the passage's range there. */
function rangeOf(blocks: ReadonlyArray<HTMLElement>, comment: GuideComment): Range | null {
  const quote = squash(comment.quote)
  if (quote === "" || comment.anchor.file !== undefined) return null
  const before = squash(comment.anchor.before ?? "")
  const texts = blocks.map((b) => squash(b.textContent ?? ""))
  const exact = before === "" ? -1 : texts.findIndex((t) => t.includes(before + quote))
  const at = exact >= 0 ? exact : texts.findIndex((t) => t.includes(quote))
  const block = blocks[at]
  return block === undefined ? null : rangeIn(block, comment.quote, comment.anchor.before)
}

/** Marks the passages the page's questions are about, the pointed-at one stronger, and keeps them marked as the page's text is drawn again. */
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
    // A block drawn again (its code's colours coming in) has new text nodes: its marks are found again.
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

/** One page: its text, the offer to ask about what is selected in it, and its questions. */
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

  /** What is selected now, if it's text of one of the page's blocks. */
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
  // A selection made with the keyboard, or let go of anywhere, is read too.
  useEffect(() => {
    const changed = () => {
      if (window.getSelection()?.isCollapsed !== false) setPick(null)
    }
    document.addEventListener("selectionchange", changed)
    return () => document.removeEventListener("selectionchange", changed)
  }, [])

  /** A click on a passage that was asked about shows its question. */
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

  const ask = () => {
    if (pick === null) return
    setDraft({ block: pick.block, quote: pick.quote, before: pick.before })
    setPick(null)
    window.getSelection()?.removeAllRanges()
  }
  return (
    <GuideContext.Provider value={value}>
      <article ref={setArticle} className="relative" onMouseUp={read} onKeyUp={read} onClick={onClick} data-testid="guide-page">
        <GuideMarkdown text={page.content} comments={comments} />
        {pick !== null && (
          <button
            type="button"
            // The selection stays as it is while the button is pressed.
            onMouseDown={(e) => e.preventDefault()}
            onClick={ask}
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

/** The guide's pages, as a list to pick from. */
function Pages({
  pages,
  current,
  waiting,
  onPage,
}: {
  pages: ReadonlyArray<GuidePage>
  current: string
  waiting: ReadonlyMap<string, number>
  onPage: (path: string) => void
}) {
  return (
    <nav aria-label="The guide's pages" className="space-y-0.5">
      {pages.map((p, i) => (
        <button
          key={p.path}
          type="button"
          aria-current={p.path === current ? "page" : undefined}
          onClick={() => onPage(p.path)}
          className={clsx(
            "flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left text-[12.5px]",
            p.path === current ? "bg-raised text-fg" : "text-muted hover:bg-white/[0.03] hover:text-fg",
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
  )
}

/** Below this width the list of pages is a menu above the page rather than a column beside it. */
const BESIDE = 760

/** Whether an element has room for the list of pages beside the page (taken to until it's measured). Use the returned ref on it. */
function useRoom() {
  const [el, setEl] = useState<HTMLElement | null>(null)
  const [width, setWidth] = useState<number | null>(null)
  useLayoutEffect(() => {
    if (el === null) return undefined
    const watcher = new ResizeObserver(([entry]) => {
      if (entry) setWidth(entry.contentRect.width)
    })
    watcher.observe(el)
    return () => watcher.disconnect()
  }, [el])
  return [setEl, width === null || width >= BESIDE] as const
}

/** A subject's guide. `page`: the page being read (its first, when it's none of them); `onPage` reads another. */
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
  const [frame, roomy] = useRoom()
  const narrow = !roomy
  const result = useAtomValue(query("learning.guide", host, { id: subject.id }))
  const guide = resultValue(result)
  const failed = resultError(result)
  const pages = guide?.pages
  const at = pages?.findIndex((p) => p.path === page) ?? -1
  const current = pages?.[Math.max(at, 0)]
  const all = guide?.comments
  // A page's questions; on the first page, those whose page isn't in the guide too (the host moves them when a page goes:
  // this is for one it didn't), so none is on no page.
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
      <div ref={frame} className="h-full overflow-y-auto">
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
    <div ref={frame} className="flex h-full min-h-0" data-testid="guide">
      {!narrow && (
        <aside className="w-60 shrink-0 overflow-y-auto border-r border-line bg-panel/40 p-3">
          <div className="mb-2 px-2 text-[11px] font-semibold tracking-wide text-faint uppercase">Guide</div>
          <Pages pages={pages} current={current.path} waiting={waiting} onPage={onPage} />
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
      {/* A page read from its top: another page is another scroller. */}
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
