import { useAtom, useAtomValue } from "@effect/atom-react"
import { query, type HostTask as Task, type QueryOptions } from "@huntaway/client"
import { TaskId, type GitFileContent, type GitSymbolHit, type GitTree } from "@huntaway/contracts"
import { outline, wordAt } from "@huntaway/shared"
import { clsx } from "clsx"
import { ArrowLeft, Copy, ListTree, X } from "lucide-react"
import {
  memo,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
} from "react"
import { codeIgnoredAtom } from "../../state/prefs"
import { useVisible } from "../../state/visibility"
import { langFor, runStyle, useTextHighlight, type Run } from "../changes/highlight"
import { MarkdownView } from "../task/thread/MarkdownView"
import { copyText, IconButton, Loading, resultValue } from "../ui"
import { codeState, FileTree, goBack, goTo, toggleFolder, TreeSplit, useTreePane, type Looked } from "./FileTree"
import { pieces, splitLines } from "./lines"
import { ancestors, baseName, filesAsked } from "./tree"

const README = /^readme(?:\.(?:md|markdown|txt|rst))?$/i
const size = (n: number) => (n < 1024 ? `${n} B` : n < 1024 * 1024 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1024 / 1024).toFixed(1)} MB`)

export function CodeView({ task }: { task: Task }) {
  const h = task.host_id
  const id = TaskId.make(task.id)
  const visible = useVisible()
  const reads: QueryOptions = { refresh: visible ? "10 seconds" : undefined, focus: true }
  const status = resultValue(useAtomValue(query("git.status", h, { id })))
  const key = `${h}:${task.id}`
  const [s, setS] = useAtom(codeState(key))
  const [ignoredFlag, setIgnoredFlag] = useAtom(codeIgnoredAtom)
  const showIgnored = ignoredFlag === "1"
  const [last, setLast] = useState<{ readonly key: string; readonly tree: GitTree } | null>(null)
  const lastTree = last?.key === key ? last.tree : undefined
  const asked = useMemo(() => filesAsked(showIgnored, s.open), [showIgnored, s.open])
  const treeResult = useAtomValue(query("git.files", h, { id, ...asked }, reads))
  const fresh = resultValue(treeResult)
  if (fresh !== undefined && fresh !== lastTree) setLast({ key, tree: fresh })

  const { root, filterRef, narrow, treeShown, setTreeShown, focusView, askFind } = useTreePane(s.at === null)
  const tree = fresh ?? lastTree
  const folder = tree?.folder ?? ""
  const readme = tree?.files.find((p) => p.startsWith(folder) && README.test(p.slice(folder.length)))
  const at = useMemo(() => s.at ?? (readme ? { path: readme, line: null } : null), [s.at, readme])

  const open = useCallback(
    (path: string, line: number | null = null) => {
      setS((x) => goTo(x, { path, line }))
      setTreeShown(false)
    },
    [setS, setTreeShown],
  )
  const openFile = useCallback(
    (path: string) => {
      open(path)
      focusView()
    },
    [open, focusView],
  )
  const toggle = useCallback((f: string) => setS((x) => toggleFolder(x, f)), [setS])
  const look = useCallback(
    (name: string | null) =>
      setS((x) => {
        const from = (x.at ?? at)?.path
        return { ...x, symbol: name && from ? { name, from } : null }
      }),
    [setS, at],
  )
  const onLine = useCallback((line: number) => at && setS((x) => ({ ...goTo(x, { path: at.path, line }), back: x.back })), [setS, at])
  const back = () => {
    setS(goBack)
    focusView()
  }

  const onKey = (e: ReactKeyboardEvent) => {
    const typing = e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement
    if (e.key === "t" && !typing && !e.metaKey && !e.ctrlKey && !e.altKey) {
      e.preventDefault()
      askFind()
    } else if (e.key === "Escape" && !typing && (s.symbol || s.outline)) {
      e.preventDefault()
      e.stopPropagation()
      setS((x) => ({ ...x, symbol: null, outline: false }))
    } else if (e.key === "ArrowLeft" && e.altKey && s.back.length > 0) {
      e.preventDefault()
      back()
    }
  }

  const closePanel = (clear: "symbol" | "outline") => {
    if (clear === "symbol") look(null)
    else setS((x) => ({ ...x, outline: false }))
    focusView()
  }
  const panel = s.symbol ? (
    <SymbolPanel h={h} id={id} looked={s.symbol} at={at} onOpen={open} onClose={() => closePanel("symbol")} />
  ) : s.outline && at ? (
    <OutlinePanel h={h} id={id} path={at.path} reads={reads} line={at.line} onLine={(line) => open(at.path, line)} onClose={() => closePanel("outline")} />
  ) : null

  const treeOf = (t: GitTree) =>
    t.available ? (
      <FileTree
        tree={t}
        changed={status?.files ?? []}
        open={s.open}
        at={at?.path ?? null}
        filterRef={filterRef}
        showIgnored={showIgnored}
        onIgnored={(show) => setIgnoredFlag(show ? "1" : "0")}
        onOpen={openFile}
        onToggle={toggle}
      />
    ) : (
      <div className="p-3 text-[12.5px] text-muted">No files to show: {t.reason ?? "not a git repository"}.</div>
    )

  return (
    <div ref={root} tabIndex={-1} onKeyDown={onKey} className="flex h-full min-h-0 outline-none" data-testid="code-view">
      <TreeSplit
        narrow={narrow}
        treeShown={treeShown}
        onShowTree={() => setTreeShown(true)}
        tree={
          <Loading result={treeResult} {...(lastTree ? { waiting: treeOf(lastTree) } : {})}>
            {treeOf}
          </Loading>
        }
        header={
          <>
            <IconButton title="Back (Alt+←)" onClick={back} disabled={s.back.length === 0} className="disabled:opacity-30">
              <ArrowLeft size={14} />
            </IconButton>
            {at ? (
              <Crumbs
                path={at.path}
                folder={folder}
                onFolder={(f) => {
                  setS((x) => ({ ...x, open: new Set([...x.open, ...ancestors(`${f}/x`)]) }))
                  setTreeShown(true)
                }}
              />
            ) : (
              <span className="text-[12px] text-faint">Pick a file</span>
            )}
            {at && (
              <>
                <FileFacts h={h} id={id} path={at.path} reads={reads} />
                <IconButton title="Copy the path" onClick={() => copyText(at.path)}>
                  <Copy size={13} />
                </IconButton>
                <IconButton
                  title="Symbols in this file"
                  onClick={() => setS((x) => ({ ...x, outline: !(x.outline && !x.symbol), symbol: null }))}
                  className={clsx(s.outline && !s.symbol && "bg-raised text-fg")}
                >
                  <ListTree size={14} />
                </IconButton>
              </>
            )}
          </>
        }
        body={
          <div className={clsx("flex min-h-0 flex-1", narrow && "flex-col")}>
            <div className="min-h-0 min-w-0 flex-1">
              {at ? (
                <FileBody key={at.path} h={h} id={id} path={at.path} line={at.line} reads={reads} mark={s.symbol?.name ?? null} onLook={look} onLine={onLine} />
              ) : (
                <div className="p-6 text-[13px] text-muted">
                  Pick a file in the tree, or press <kbd className="rounded border border-line px-1 text-[11px]">t</kbd> to find one. Click a name in a file to
                  see where it&apos;s defined and used.
                </div>
              )}
            </div>
            {panel && <aside className={clsx("flex min-h-0 flex-col border-line", narrow ? "h-2/5 border-t" : "w-80 shrink-0 border-l")}>{panel}</aside>}
          </div>
        }
      />
    </div>
  )
}

function Crumbs({ path, folder, onFolder }: { path: string; folder: string; onFolder: (folder: string) => void }) {
  const parts = path.slice(folder.length).split("/")
  return (
    <div className="flex min-w-0 flex-1 items-center overflow-hidden font-mono text-[12px] whitespace-nowrap" title={path} data-testid="code-path">
      {parts.map((p, i) => {
        const last = i === parts.length - 1
        const full = folder + parts.slice(0, i + 1).join("/")
        return (
          <span key={full} className={clsx("flex items-center", last ? "min-w-0 shrink" : "shrink-0")}>
            {last ? (
              <span className="truncate text-fg">{p}</span>
            ) : (
              <>
                <button className="text-muted hover:text-fg hover:underline" onClick={() => onFolder(full)}>
                  {p}
                </button>
                <span className="px-1 text-faint">/</span>
              </>
            )}
          </span>
        )
      })}
    </div>
  )
}

function FileFacts({ h, id, path, reads }: { h: string; id: TaskId; path: string; reads: QueryOptions }) {
  const f = resultValue(useAtomValue(query("git.readFile", h, { id, path }, reads)))
  if (!f || f.path !== path) return null
  const lines = f.text === undefined ? null : f.text.split("\n").length - (f.text.endsWith("\n") ? 1 : 0)
  return (
    <span className="shrink-0 px-1 text-[11px] text-faint">
      {lines !== null && `${lines.toLocaleString()} lines · `}
      {size(f.size)}
    </span>
  )
}

function FileBody({
  h,
  id,
  path,
  line,
  reads,
  mark,
  onLook,
  onLine,
}: {
  h: string
  id: TaskId
  path: string
  line: number | null
  reads: QueryOptions
  mark: string | null
  onLook: (name: string) => void
  onLine: (line: number) => void
}) {
  const result = useAtomValue(query("git.readFile", h, { id, path }, reads))
  const markdown = langFor(path) === "markdown"
  const [preview, setPreview] = useState(markdown && line === null)
  const [lineWas, setLineWas] = useState(line)
  if (lineWas !== line) {
    setLineWas(line)
    if (line !== null) setPreview(false)
  }
  return (
    <Loading result={result}>
      {(f: GitFileContent) =>
        f.binary ? (
          <div className="p-6 text-[13px] text-muted">{`A binary file (${size(f.size)}).`}</div>
        ) : f.too_large ? (
          <div className="p-6 text-[13px] text-muted">{`Too large to show here (${size(f.size)}).`}</div>
        ) : (
          <div className="flex h-full min-h-0 flex-col">
            {(markdown || f.not_utf8) && (
              <div className="flex shrink-0 items-center gap-2 border-b border-line/60 px-3 py-1 text-[11.5px]">
                {f.not_utf8 && <span className="text-amber-300">Not UTF-8: shown with what couldn&apos;t be read replaced.</span>}
                {markdown && (
                  <div className="ml-auto flex rounded-md border border-line p-0.5">
                    {(["Preview", "Code"] as const).map((v) => (
                      <button
                        key={v}
                        onClick={() => setPreview(v === "Preview")}
                        className={clsx("rounded px-2 py-0.5", preview === (v === "Preview") ? "bg-raised text-fg" : "text-muted hover:text-fg")}
                      >
                        {v}
                      </button>
                    ))}
                  </div>
                )}
              </div>
            )}
            <div className="min-h-0 flex-1">
              {markdown && preview ? (
                <div className="h-full overflow-auto px-6 py-4">
                  <MarkdownView text={f.text ?? ""} />
                </div>
              ) : (
                <CodeLines path={path} text={f.text ?? ""} line={line} mark={mark} onLook={onLook} onLine={onLine} />
              )}
            </div>
          </div>
        )
      }
    </Loading>
  )
}

const LINE_H = 20
const ALL_UP_TO = 3000
const OVERSCAN = 80
const LINE_MARK = "rounded-[2px] bg-amber-400/20 outline outline-1 outline-amber-400/40"

function CodeLines({
  path,
  text,
  line,
  mark,
  onLook,
  onLine,
}: {
  path: string
  text: string
  line: number | null
  mark: string | null
  onLook: (name: string) => void
  onLine: (line: number) => void
}) {
  const lines = useMemo(() => splitLines(text), [text])
  const runs = useTextHighlight(path, text, lines.length)
  const box = useRef<HTMLDivElement>(null)
  const [view, setView] = useState({ top: 0, height: 1000 })
  const windowed = lines.length > ALL_UP_TO
  const first = windowed ? Math.max(0, Math.floor(view.top / LINE_H) - OVERSCAN) : 0
  const last = windowed ? Math.min(lines.length, Math.ceil((view.top + view.height) / LINE_H) + OVERSCAN) : lines.length
  const digits = String(lines.length).length
  const columns = useMemo(() => (windowed ? lines.reduce((m, l) => Math.max(m, l.length + 3 * (l.split("\t").length - 1)), 0) : 0), [lines, windowed])

  useLayoutEffect(() => {
    const el = box.current
    if (!el || line === null) return
    const y = (line - 1) * LINE_H
    if (y < el.scrollTop || y > el.scrollTop + el.clientHeight - 2 * LINE_H) el.scrollTop = Math.max(0, y - el.clientHeight / 3)
  }, [line])

  const onClick = (e: ReactMouseEvent) => {
    const sel = globalThis.getSelection()
    if (!sel || !sel.isCollapsed || !sel.anchorNode || e.button !== 0) return
    const code = e.target instanceof Element ? e.target.closest("[data-code]") : null
    const row = code?.closest("[data-n]")
    if (!code || !row || !code.contains(sel.anchorNode)) return
    const range = document.createRange()
    range.setStart(code, 0)
    range.setEnd(sel.anchorNode, sel.anchorOffset)
    const word = wordAt(lines[Number(row.getAttribute("data-n"))] ?? "", range.toString().length)
    if (word) onLook(word.name)
  }

  return (
    <div
      ref={box}
      onScroll={windowed ? (e) => setView({ top: e.currentTarget.scrollTop, height: e.currentTarget.clientHeight }) : undefined}
      onClick={onClick}
      className="h-full overflow-auto py-1 font-mono text-[12.5px] leading-5"
      style={runs ? runStyle(0) : undefined}
      data-testid="code-lines"
    >
      <div
        className="w-max min-w-full"
        style={windowed ? { height: lines.length * LINE_H, minWidth: `calc(${columns + digits + 7}ch)`, paddingTop: first * LINE_H } : undefined}
      >
        {Array.from({ length: last - first }, (_, k) => first + k).map((n) => (
          <Line key={n} n={n} text={lines[n] ?? ""} runs={runs?.[n]} mark={mark} on={line === n + 1} digits={digits} onLine={onLine} />
        ))}
      </div>
    </div>
  )
}

const Line = memo(function Line({
  n,
  text,
  runs,
  mark,
  on,
  digits,
  onLine,
}: {
  n: number
  text: string
  runs: Run[] | undefined
  mark: string | null
  on: boolean
  digits: number
  onLine: (line: number) => void
}) {
  return (
    <div data-n={n} className={clsx("flex h-5 whitespace-pre", on && "bg-accent/15")}>
      <span
        onClick={() => onLine(n + 1)}
        className={clsx(
          "sticky left-0 shrink-0 cursor-pointer pr-[2ch] text-right select-none hover:text-muted",
          on ? "bg-[#1a1a2e] text-muted" : "bg-bg text-faint/70",
        )}
        style={{ width: `${digits + 3}ch` }}
      >
        {n + 1}
      </span>
      <span data-code className="pr-6 [tab-size:4]">
        {text
          ? pieces(text, runs, mark).map((p) => (
              <span key={p.at} style={p.style ? runStyle(p.style) : undefined} className={p.mark ? LINE_MARK : undefined}>
                {p.text}
              </span>
            ))
          : " "}
      </span>
    </div>
  )
})

function SidePanel({
  label,
  title,
  closeTitle,
  onClose,
  children,
}: {
  label: string
  title: ReactNode
  closeTitle: string
  onClose: () => void
  children: ReactNode
}) {
  return (
    <div className="flex min-h-0 flex-1 flex-col" aria-label={label}>
      <div className="flex items-center gap-2 border-b border-line px-3 py-2">
        {title}
        <IconButton title={closeTitle} onClick={onClose}>
          <X size={14} />
        </IconButton>
      </div>
      {children}
    </div>
  )
}

function SymbolPanel({
  h,
  id,
  looked,
  at,
  onOpen,
  onClose,
}: {
  h: string
  id: TaskId
  looked: Looked
  at: { readonly path: string; readonly line: number | null } | null
  onOpen: (path: string, line: number) => void
  onClose: () => void
}) {
  const result = useAtomValue(query("git.symbol", h, { id, name: looked.name, path: looked.from }, { focus: true }))
  return (
    <SidePanel
      label="Symbol"
      title={<span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-fg">{looked.name}</span>}
      closeTitle="Close (Esc)"
      onClose={onClose}
    >
      <div className="min-h-0 flex-1 overflow-auto pb-3 text-[12px]">
        <Loading result={result} waiting={<div className="px-3 py-2 text-faint">Searching…</div>}>
          {(r) => (
            <>
              <SymbolSection title="Definitions" hits={r.hits.filter((x) => x.definition)} name={r.name} at={at} empty="No definition found." onOpen={onOpen} />
              <SymbolSection title="References" hits={r.hits.filter((x) => !x.definition)} name={r.name} at={at} empty="No other uses." onOpen={onOpen} />
              {r.truncated && <div className="px-3 pt-2 text-[11px] text-faint">Only the first 1,000 lines are shown.</div>}
              <div className="px-3 pt-3 text-[11px] text-faint">Found by searching for the name as a word, so a definition is a line that looks like one.</div>
            </>
          )}
        </Loading>
      </div>
    </SidePanel>
  )
}

function SymbolSection({
  title,
  hits,
  name,
  at,
  empty,
  onOpen,
}: {
  title: string
  hits: ReadonlyArray<GitSymbolHit>
  name: string
  at: { readonly path: string; readonly line: number | null } | null
  empty: string
  onOpen: (path: string, line: number) => void
}) {
  const files = useMemo(() => {
    const by = new Map<string, Array<GitSymbolHit>>()
    for (const x of hits) by.set(x.path, [...(by.get(x.path) ?? []), x])
    return [...by]
  }, [hits])
  return (
    <section className="pt-2">
      <h3 className="px-3 pb-1 text-[11px] font-medium tracking-wide text-faint uppercase">
        {title} <span className="font-normal">{hits.length}</span>
      </h3>
      {files.length === 0 && <div className="px-3 text-faint">{empty}</div>}
      {files.map(([path, list]) => (
        <div key={path} className="pb-1">
          <div className="flex min-w-0 items-baseline gap-1.5 px-3 pt-1" title={path}>
            <span className="shrink-0 text-muted">{baseName(path)}</span>
            <span className="truncate text-[11px] text-faint">{path.slice(0, path.length - baseName(path).length)}</span>
          </div>
          {list.map((x) => {
            const indent = x.text.length - x.text.trimStart().length
            const text = x.text.slice(indent)
            const col = x.column - indent
            return (
              <button
                key={x.line}
                onClick={() => onOpen(x.path, x.line)}
                className={clsx(
                  "flex w-full gap-2 px-3 py-0.5 text-left font-mono text-[11.5px]",
                  at?.path === x.path && at.line === x.line ? "bg-accent/20 text-fg" : "text-muted hover:bg-raised hover:text-fg",
                )}
              >
                <span className="w-[4ch] shrink-0 text-right text-faint">{x.line}</span>
                {x.column < 0 || col < 0 ? (
                  <span className="min-w-0 truncate">{text}</span>
                ) : (
                  <span className="min-w-0 truncate whitespace-pre">
                    {text.slice(0, col)}
                    <span className="rounded-[2px] bg-amber-400/20 text-fg">{text.slice(col, col + name.length)}</span>
                    {text.slice(col + name.length)}
                  </span>
                )}
              </button>
            )
          })}
        </div>
      ))}
    </section>
  )
}

function OutlinePanel({
  h,
  id,
  path,
  reads,
  line,
  onLine,
  onClose,
}: {
  h: string
  id: TaskId
  path: string
  reads: QueryOptions
  line: number | null
  onLine: (line: number) => void
  onClose: () => void
}) {
  const result = useAtomValue(query("git.readFile", h, { id, path }, reads))
  const [filter, setFilter] = useState("")
  return (
    <SidePanel label="Outline" title={<span className="min-w-0 flex-1 text-[12px] text-fg">Symbols in this file</span>} closeTitle="Close" onClose={onClose}>
      <div className="px-2 pt-2">
        <input
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="Filter symbols"
          className="w-full rounded-md border border-line bg-bg px-2 py-1 text-[12px] text-fg outline-none placeholder:text-faint focus:border-accent/60"
        />
      </div>
      <div className="min-h-0 flex-1 overflow-auto py-2 text-[12px]">
        <Loading result={result}>{(f) => <Outline text={f.text ?? ""} path={path} filter={filter} line={line} onLine={onLine} />}</Loading>
      </div>
    </SidePanel>
  )
}

function Outline({ text, path, filter, line, onLine }: { text: string; path: string; filter: string; line: number | null; onLine: (line: number) => void }) {
  const entries = useMemo(() => outline(text, path), [text, path])
  const q = filter.trim().toLowerCase()
  const shown = q ? entries.filter((e) => e.name.toLowerCase().includes(q)) : entries
  const steps = useMemo(() => [...new Set(entries.map((e) => e.depth))].toSorted((a, b) => a - b), [entries])
  if (shown.length === 0) return <div className="px-3 text-faint">{entries.length === 0 ? "No symbols found." : "None match."}</div>
  return (
    <>
      {shown.map((e) => (
        <button
          key={e.line}
          onClick={() => onLine(e.line)}
          className={clsx(
            "flex w-full items-baseline gap-2 py-0.5 pr-3 text-left font-mono text-[11.5px]",
            e.line === line ? "bg-accent/20 text-fg" : "text-muted hover:bg-raised hover:text-fg",
          )}
          style={{ paddingLeft: `${12 + (q ? 0 : steps.indexOf(e.depth)) * 12}px` }}
        >
          <span className="min-w-0 flex-1 truncate">{e.name}</span>
          <span className="shrink-0 text-[10.5px] text-faint">{e.line}</span>
        </button>
      ))}
    </>
  )
}
