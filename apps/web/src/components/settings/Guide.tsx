import { useAtomValue } from "@effect/atom-react"
import { clsx } from "clsx"
import { Effect } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { ExternalLink } from "lucide-react"
import { Children, createContext, isValidElement, useContext, useEffect, useMemo, useRef, type ReactNode, type RefObject } from "react"
import ReactMarkdown, { type Components } from "react-markdown"
import remarkGfm from "remark-gfm"
import { GUIDE_PAGES, guideLink, headings, isGuidePage, loadGuidePage, namedPage, REPO_URL, slug } from "../../guide"
import { href } from "../../router"
import { navigate } from "../../state/route"
import { WindowControlsSpace } from "../layout/WindowControls"
import { MenuButton } from "../ui"
import { openGuide, scrollToHeading } from "./GuideLink"
import { SelectOpts } from "./parts"

const textOf = (node: ReactNode): string =>
  Children.toArray(node)
    .map((c) => (typeof c === "string" || typeof c === "number" ? String(c) : isValidElement<{ children?: ReactNode }>(c) ? textOf(c.props.children) : ""))
    .join("")

const PageContext = createContext<{ page: string; root: RefObject<HTMLElement | null> }>({ page: "", root: { current: null } })

const heading =
  (Tag: "h1" | "h2" | "h3" | "h4") =>
  ({ children }: { children?: ReactNode }) => (
    <Tag id={slug(textOf(children))} className="scroll-mt-4">
      {children}
    </Tag>
  )

function GuideAnchor({ href: to, children }: { href?: string | undefined; children?: ReactNode }) {
  const { page, root } = useContext(PageContext)
  if (!to) return <a>{children}</a>
  const link = guideLink(to, page)
  if (link.kind === "external")
    return (
      <a href={link.url} target="_blank" rel="noreferrer">
        {children}
      </a>
    )
  return (
    <a
      href={href({ name: "guide", page: link.page }) + (link.hash ? `#${link.hash}` : "")}
      onClick={(e) => openGuide(e, link.page, link.hash, page, root.current)}
    >
      {children}
    </a>
  )
}

function GuideCode({ children, className }: { children?: ReactNode; className?: string | undefined }) {
  const { page, root } = useContext(PageContext)
  const named = !className && typeof children === "string" ? namedPage(children) : null
  if (!named) return <code className={className}>{children}</code>
  return (
    <a href={href({ name: "guide", page: named })} onClick={(e) => openGuide(e, named, undefined, page, root.current)}>
      <code>{children}</code>
    </a>
  )
}

const components: Components = {
  h1: heading("h1"),
  h2: heading("h2"),
  h3: heading("h3"),
  h4: heading("h4"),
  a: ({ href: to, children }) => <GuideAnchor href={to}>{children}</GuideAnchor>,
  code: ({ children, className }) => <GuideCode className={className}>{children}</GuideCode>,
  img: ({ src, alt }) => (
    <a href={typeof src === "string" ? src : undefined} target="_blank" rel="noreferrer">
      {alt || String(src)}
    </a>
  ),
}

const guidePage = Atom.family((page: string) =>
  Atom.make(Effect.tryPromise({ try: () => loadGuidePage(page), catch: () => null }).pipe(Effect.orElseSucceed(() => null))),
)

export function Guide({ page: wanted }: { page?: string | undefined }) {
  const page = wanted ?? GUIDE_PAGES[0].page
  const main = useRef<HTMLElement>(null)
  const text = useAtomValue(guidePage(page))
  const loaded = AsyncResult.isSuccess(text) ? text.value : undefined
  useEffect(() => {
    if (loaded != null) scrollToHeading(window.location.hash.slice(1) || undefined, main.current)
  }, [loaded])
  useEffect(() => {
    const back = (): void => scrollToHeading(window.location.hash.slice(1) || undefined, main.current)
    window.addEventListener("popstate", back)
    return () => window.removeEventListener("popstate", back)
  }, [])
  const sections = useMemo(() => (loaded ? headings(loaded) : []), [loaded])
  const pageContext = useMemo(() => ({ page, root: main }), [page])

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-5 narrow:px-3">
        <MenuButton />
        <h1 className="text-[14px] font-semibold">Guide</h1>
        <div className="no-drag hidden min-w-0 narrow:flex">
          <SelectOpts
            aria-label="Guide page"
            className="min-w-0 rounded-md border border-line bg-panel px-2 py-1 text-[12px]"
            value={page}
            onChange={(v) => navigate({ name: "guide", page: v })}
            options={GUIDE_PAGES.map((p) => [p.page, p.title])}
          />
        </div>
        <a
          href={`${REPO_URL}docs/guide/${page}.md`}
          target="_blank"
          rel="noreferrer"
          className="no-drag ml-auto flex shrink-0 items-center gap-1 text-[12px] whitespace-nowrap text-muted hover:text-fg"
          title="This page on GitHub"
        >
          <span className="narrow:hidden">On GitHub</span> <ExternalLink size={12} />
        </a>
        <WindowControlsSpace side="right" className="-mr-5" />
      </header>
      <div className="flex min-h-0 flex-1">
        <nav aria-label="Guide pages" className="w-60 shrink-0 overflow-y-auto border-r border-line p-2 narrow:hidden">
          {GUIDE_PAGES.map((p) => (
            <div key={p.page}>
              <a
                href={href({ name: "guide", page: p.page })}
                onClick={(e) => openGuide(e, p.page, undefined, page, main.current)}
                aria-current={p.page === page ? "page" : undefined}
                className={clsx("block rounded-md px-2 py-1 text-[13px]", p.page === page ? "bg-raised text-fg" : "text-muted hover:text-fg")}
              >
                {p.title}
              </a>
              {p.page === page && sections.length > 0 && (
                <div className="my-1 ml-2 border-l border-line pl-2">
                  {sections.map((s) => (
                    <a
                      key={s.id}
                      href={`${href({ name: "guide", page })}#${s.id}`}
                      onClick={(e) => openGuide(e, page, s.id, page, main.current)}
                      className="block truncate rounded px-2 py-0.5 text-[12px] text-faint hover:text-fg"
                      title={s.text}
                    >
                      {s.text}
                    </a>
                  ))}
                </div>
              )}
            </div>
          ))}
        </nav>
        <main ref={main} className="min-w-0 flex-1 overflow-y-auto px-8 py-6 narrow:px-4">
          {!isGuidePage(page) || loaded === null ? (
            <p className="text-[13px] text-muted">The guide has no page “{page}”.</p>
          ) : loaded === undefined ? null : (
            <div className="mx-auto max-w-4xl">
              <div className="prose-chat">
                <PageContext value={pageContext}>
                  <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
                    {loaded}
                  </ReactMarkdown>
                </PageContext>
              </div>
            </div>
          )}
        </main>
      </div>
    </div>
  )
}
