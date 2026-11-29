// HE-137: a guide's page, drawn (docs/plan/16-learning.md, "The guide on the web"): Markdown as a thread draws it, with
// the board's own fences (`editor`: a code editor on a file; `answer`: an answer kept folded; `mermaid`: a diagram),
// and under each of its top-level blocks the questions asked about it. Where a question goes is worked out as the
// page is read (`anchors.ts`), so a page published again keeps its questions where their passages are now.
import { ANSWER_FENCE, EDITOR_FENCE, fileRefText, parseEditorFence, type GuideComment } from "@huntaway/contracts"
import { Predicate, Result } from "effect"
import { ChevronRight } from "lucide-react"
import { memo, useEffect, useMemo, useState, type ComponentProps } from "react"
import ReactMarkdown, { type Components, type ExtraProps } from "react-markdown"
import remarkGfm from "remark-gfm"
import { diagramImage, renderMermaid, svgWidth } from "../../task/mermaid"
import { DocLink } from "../../task/thread/DocLink"
import { HighlightedCode } from "../../task/thread/HighlightedCode"
import { Markdown } from "../../task/thread/Markdown"
import { remarkTaskRefs, TASK_REF_TAG } from "../../task/thread/taskRefs"
import { TaskRef } from "../../task/thread/TaskRef"
import { errorText } from "../../ui"
import { place, type Block } from "./anchors"
import { useGuide } from "./context"
import { EditorBlock } from "./EditorBlock"
import { AskBox, CommentThread } from "./Thread"

/** The element put after each block, which draws the questions asked about it. */
const SLOT = "guide-slot"
/** The slot after the last block: the questions the page has no place for. */
const REST = "rest"

/** A node of the page as it's read (hast), as far as this file reads one. */
interface PageNode {
  readonly type: string
  readonly tagName?: string
  readonly value?: string
  properties?: Readonly<Record<string, unknown>>
  children?: Array<PageNode>
  readonly data?: { readonly meta?: unknown }
}

/** What react-markdown gives a component as its node, read as this file reads one. */
const isNode = (x: unknown): x is PageNode => Predicate.isReadonlyObject(x) && typeof x["type"] === "string"

const textOf = (node: PageNode): string => (node.type === "text" ? (node.value ?? "") : (node.children ?? []).map(textOf).join(""))

/** A `<pre>`'s fence: its language, what follows it on its first line, and its text. */
function fenceOf(pre: PageNode | undefined): { readonly lang: string | null; readonly meta: string; readonly text: string } | null {
  const code = pre?.children?.[0]
  if (pre?.tagName !== "pre" || code?.tagName !== "code") return null
  const classes: unknown = code.properties?.["className"]
  const cls = (Array.isArray(classes) ? classes : []).find((c): c is string => typeof c === "string" && c.startsWith("language-"))
  const meta: unknown = code.data?.meta
  return { lang: cls === undefined ? null : cls.slice("language-".length), meta: typeof meta === "string" ? meta : "", text: textOf(code).replace(/\n$/, "") }
}

/** The file an `editor` fence is on, as `repo:<path>`; null for any other block. */
const editorFile = (node: PageNode): string | null => {
  const fence = fenceOf(node)
  if (fence?.lang !== EDITOR_FENCE) return null
  const read = parseEditorFence(fence.meta)
  return Result.isSuccess(read) ? fileRefText(read.success.file) : null
}

/** The element after a block that names the questions asked about it. */
const slot = (block: string, comments: ReadonlyArray<GuideComment>): PageNode => ({
  type: "element",
  tagName: SLOT,
  properties: { block, ids: comments.map((c) => c.id).join(" ") },
  children: [],
})

/**
 * Numbers the page's top-level blocks (`data-block`), and puts after each a slot naming the questions asked about it,
 * with a last one for the questions the page has no place for.
 */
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

/** The questions of a block, and the one being written under it. */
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

/** An answer kept folded until the reader opens it. */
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
        <ChevronRight size={13} className={open ? "rotate-90 transition-transform" : "transition-transform"} />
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

/** A Mermaid diagram, drawn as an image (so it can't run anything); its source while it's being drawn, or when it can't be. */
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

// An image is a link to it rather than loaded, as in a thread: an agent's `![](https://…/?k=<secret>)` would send the
// secret out as soon as the page was shown.
const imageLink = ({ src, alt }: { src?: unknown; alt?: string | undefined }) => {
  const href = typeof src === "string" ? src : undefined
  return (
    <a href={href} target="_blank" rel="noreferrer">
      {alt || href}
    </a>
  )
}

const components: Components = Object.assign(
  {
    a: DocLink,
    img: imageLink,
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

/** A page's Markdown, with its questions under the blocks they're about. */
export const GuideMarkdown = memo(function GuideMarkdown({ text, comments }: { text: string; comments: ReadonlyArray<GuideComment> }) {
  // The plugin reads the questions as the page is read: a new list reads the page again.
  const rehype = useMemo(() => [[withSlots, { comments }] as [typeof withSlots, { comments: ReadonlyArray<GuideComment> }]], [comments])
  return (
    <div className="prose-chat guide-prose">
      <ReactMarkdown remarkPlugins={remark} rehypePlugins={rehype} components={components}>
        {text}
      </ReactMarkdown>
    </div>
  )
})
