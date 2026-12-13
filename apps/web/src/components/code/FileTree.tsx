import type { GitFile, GitTree } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Atom } from "effect/reactivity"
import { ChevronDown, ChevronRight, Eye, EyeOff, FileText, FolderTree, Search } from "lucide-react"
import {
  memo,
  useCallback,
  useDeferredValue,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react"
import { IconButton } from "../ui"
import { ancestors, baseName, buildTree, findFiles, rows, type Row } from "./tree"

export interface Place {
  readonly path: string
  readonly line: number | null
}
export interface Looked {
  readonly name: string
  readonly from: string
}
export interface CodeState {
  readonly at: Place | null
  readonly back: ReadonlyArray<Place>
  readonly open: ReadonlySet<string>
  readonly symbol: Looked | null
  readonly outline: boolean
}

const START: CodeState = { at: null, back: [], open: new Set(), symbol: null, outline: false }
export const codeState = Atom.family((_key: string) => Atom.make(START).pipe(Atom.keepAlive))

const withAncestors = (open: ReadonlySet<string>, path: string) => new Set([...open, ...ancestors(path)])

export function goTo(s: CodeState, place: Place): CodeState {
  if (s.at?.path === place.path && s.at.line === place.line) return s
  return { ...s, at: place, back: s.at ? [...s.back, s.at].slice(-50) : s.back, open: withAncestors(s.open, place.path) }
}

export function goBack(s: CodeState): CodeState {
  const at = s.back.at(-1)
  return at ? { ...s, at, back: s.back.slice(0, -1), open: withAncestors(s.open, at.path) } : s
}

export function toggleFolder(s: CodeState, path: string): CodeState {
  const open = new Set(s.open)
  if (!open.delete(path)) open.add(path)
  return { ...s, open }
}

const NARROW = 760

export function useTreePane(initialTreeShown = true) {
  const root = useRef<HTMLDivElement>(null)
  const filterRef = useRef<HTMLInputElement>(null)
  const [narrow, setNarrow] = useState(false)
  const [treeShown, setTreeShown] = useState(initialTreeShown)
  const [findAsked, setFindAsked] = useState(0)
  useLayoutEffect(() => {
    if (findAsked > 0) filterRef.current?.focus()
  }, [findAsked])
  useLayoutEffect(() => {
    const el = root.current
    if (!el) return undefined
    const ro = new ResizeObserver(([e]) => {
      if (e) setNarrow(e.contentRect.width < NARROW)
    })
    ro.observe(el)
    return () => ro.disconnect()
  }, [])
  const focusView = useCallback(() => root.current?.focus({ preventScroll: true }), [])
  useEffect(focusView, [focusView])
  const askFind = () => {
    setTreeShown(true)
    setFindAsked((n) => n + 1)
  }
  return { root, filterRef, narrow, treeShown, setTreeShown, focusView, askFind }
}

export function TreeSplit({
  narrow,
  treeShown,
  onShowTree,
  tree,
  header,
  body,
}: {
  narrow: boolean
  treeShown: boolean
  onShowTree: () => void
  tree: ReactNode
  header: ReactNode
  body: ReactNode
}) {
  return (
    <>
      {(!narrow || treeShown) && <aside className={clsx("flex min-h-0 flex-col border-r border-line", narrow ? "w-full" : "w-64 shrink-0")}>{tree}</aside>}
      {(!narrow || !treeShown) && (
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex h-9 shrink-0 items-center gap-1 border-b border-line px-2">
            {narrow && (
              <IconButton title="Files" onClick={onShowTree}>
                <FolderTree size={14} />
              </IconButton>
            )}
            {header}
          </div>
          {body}
        </div>
      )}
    </>
  )
}

interface Mark {
  readonly letter: string
  readonly label: string
  readonly className: string
}

function changeOf(f: GitFile): Mark {
  if (f.x === "?") return { letter: "U", label: "untracked", className: "text-emerald-400" }
  if (f.x === "A") return { letter: "A", label: "added", className: "text-emerald-400" }
  if (f.x === "U" || f.y === "U") return { letter: "!", label: "conflicted", className: "text-red-400" }
  if (f.x === "D" || f.y === "D") return { letter: "D", label: "deleted", className: "text-red-400" }
  if (f.x === "R" || f.y === "R") return { letter: "R", label: "renamed", className: "text-sky-400" }
  return { letter: "M", label: "modified", className: "text-amber-300" }
}

export function FileTree({
  tree,
  changed,
  open,
  at,
  filterRef,
  showIgnored,
  onIgnored,
  empty = "No files.",
  onOpen,
  onToggle,
}: {
  tree: GitTree
  changed: ReadonlyArray<GitFile>
  open: ReadonlySet<string>
  at: string | null
  filterRef: RefObject<HTMLInputElement | null>
  showIgnored: boolean
  onIgnored?: (show: boolean) => void
  empty?: string
  onOpen: (path: string) => void
  onToggle: (folder: string) => void
}) {
  const [filter, setFilter] = useState("")
  const [pick, setPick] = useState(0)
  const query = useDeferredValue(filter)
  const folder = tree.folder ?? null
  const ignored = showIgnored ? tree.ignored : undefined
  const root = useMemo(() => buildTree(tree.files, folder, ignored), [tree.files, folder, ignored])
  const ignoredFiles = useMemo(() => new Set(ignored?.filter((p) => !p.endsWith("/"))), [ignored])
  const findable = useMemo(() => [...tree.files, ...ignoredFiles], [tree.files, ignoredFiles])
  const shown = useMemo(() => rows(root, open, ignoredFiles), [root, open, ignoredFiles])
  const found = useMemo(() => findFiles(findable, query), [findable, query])
  const marks = useMemo(
    () => ({ files: new Map(changed.map((f) => [f.path, changeOf(f)])), folders: new Set(changed.flatMap((f) => ancestors(f.path))) }),
    [changed],
  )
  const finding = query.trim() !== ""
  const shownPick = Math.min(pick, Math.max(0, found.length - 1))

  const onKey = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault()
      setPick(Math.max(0, Math.min(found.length - 1, shownPick + (e.key === "ArrowDown" ? 1 : -1))))
    } else if (e.key === "Enter") {
      const p = (query === filter ? found : findFiles(findable, filter))[shownPick]
      if (p) {
        onOpen(p)
        setFilter("")
      }
    } else if (e.key === "Escape" && filter) {
      e.preventDefault()
      e.stopPropagation()
      setFilter("")
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-1 p-2">
        <label className="flex items-center gap-1.5 rounded-md border border-line bg-bg px-2 py-1 focus-within:border-accent/60">
          <Search size={12} className="shrink-0 text-faint" />
          <input
            ref={filterRef}
            value={filter}
            onChange={(e) => {
              setFilter(e.target.value)
              setPick(0)
            }}
            onKeyDown={onKey}
            placeholder="Go to file"
            aria-label="Go to file"
            className="min-w-0 flex-1 bg-transparent text-[12px] text-fg outline-none placeholder:text-faint"
          />
          {!filter && <kbd className="rounded border border-line px-1 text-[10px] text-faint">t</kbd>}
        </label>
        {onIgnored && (
          <IconButton
            title={showIgnored ? "Hide ignored files" : "Show ignored files"}
            aria-pressed={showIgnored}
            onClick={() => onIgnored(!showIgnored)}
            className={clsx("shrink-0", showIgnored && "bg-raised text-fg")}
          >
            {showIgnored ? <Eye size={14} /> : <EyeOff size={14} />}
          </IconButton>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-auto pb-2 text-[12.5px]" role="tree" aria-label="Files">
        {finding ? (
          found.length === 0 ? (
            <div className="px-3 py-2 text-faint">No file matches.</div>
          ) : (
            found.map((p, i) => (
              <button
                key={p}
                onClick={() => {
                  onOpen(p)
                  setFilter("")
                }}
                onMouseEnter={() => setPick(i)}
                className={clsx("flex w-full min-w-0 items-baseline gap-2 px-3 py-0.5 text-left", i === shownPick ? "bg-raised text-fg" : "text-muted")}
              >
                <span className={clsx("shrink-0", ignoredFiles.has(p) && "opacity-60")}>{baseName(p)}</span>
                <span className="truncate text-[11px] text-faint">{p.slice(folder?.length ?? 0, p.length - baseName(p).length)}</span>
              </button>
            ))
          )
        ) : (
          shown.map((r) => (
            <TreeRow
              key={`${r.kind}:${r.path}`}
              row={r}
              selected={r.path === at}
              mark={r.kind === "file" ? (marks.files.get(r.path) ?? null) : null}
              dot={r.kind === "folder" && marks.folders.has(r.path)}
              onOpen={onOpen}
              onToggle={onToggle}
            />
          ))
        )}
        {tree.truncated && <div className="px-3 py-2 text-[11px] text-faint">Only the first 50,000 files are listed.</div>}
        {!finding && tree.files.length === 0 && <div className="px-3 py-2 text-faint">{empty}</div>}
      </div>
    </div>
  )
}

const TreeRow = memo(function TreeRow({
  row: r,
  selected,
  mark,
  dot,
  onOpen,
  onToggle,
}: {
  row: Row
  selected: boolean
  mark: Mark | null
  dot: boolean
  onOpen: (path: string) => void
  onToggle: (folder: string) => void
}) {
  const folder = r.kind === "folder"
  return (
    <button
      role="treeitem"
      aria-expanded={folder ? r.open : undefined}
      aria-selected={selected}
      title={r.ignored ? `${r.path} (ignored by git)` : mark ? `${r.path} (${mark.label})` : dot ? `${r.path} (has changes)` : r.path}
      onClick={() => (folder ? onToggle(r.path) : onOpen(r.path))}
      className={clsx(
        "flex w-full min-w-0 items-center gap-1 py-[3px] pr-2 text-left",
        selected ? "bg-accent/20 text-fg" : "text-muted hover:bg-raised hover:text-fg",
      )}
      style={{ paddingLeft: `${8 + r.depth * 12}px` }}
    >
      {folder ? (
        r.open ? (
          <ChevronDown size={13} className="shrink-0 text-faint" />
        ) : (
          <ChevronRight size={13} className="shrink-0 text-faint" />
        )
      ) : (
        <FileText size={12} className="mx-[0.5px] shrink-0 text-faint" />
      )}
      <span className={clsx("min-w-0 flex-1 truncate", mark?.className, r.ignored && "opacity-60")}>{r.name}</span>
      {mark && (
        <span aria-hidden className={clsx("shrink-0 text-[10.5px] font-medium", mark.className)}>
          {mark.letter}
        </span>
      )}
      {dot && <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-amber-300/70" />}
    </button>
  )
})
