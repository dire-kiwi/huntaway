import type { DiffResult } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Schema } from "effect"
import { FileCode } from "lucide-react"
import { useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { storedBare } from "../../../state/storage"
import { CommentsContext, DiffLines, diffRows, type Layout, type PickHow } from "../DiffLines"
import { parseDiff, type FileDiff } from "../diffs"
import { commentLines, type CommentSource } from "../lineComments"

export const layoutAtom = storedBare<Layout, "unified">("ia.changes.layout", Schema.Literals(["unified", "split"]), "unified")
const numbered = <T,>(items: ReadonlyArray<T>) => items.map((item, n) => ({ item, n }))

const fileLabel = (f: FileDiff) =>
  f.oldPath && f.newPath && f.oldPath !== f.newPath
    ? `${f.oldPath} → ${f.newPath}`
    : f.oldPath === null
      ? `${f.path} (new)`
      : f.newPath === null
        ? `${f.path} (deleted)`
        : f.path

function RawDiff({ file }: { file: FileDiff }) {
  const lines = file.combined ? file.raw : file.header.slice(1)
  return (
    <div className="w-max min-w-full px-1.5 whitespace-pre">
      {file.binary && <div className="text-muted">Binary file: stage or discard it whole from the files panel.</div>}
      {file.combined && <div className="mb-1 text-amber-300">A conflict: resolve it in the file, then stage it from the files panel.</div>}
      {numbered(lines).map(({ item: l, n }) => (
        <div
          key={n}
          className={clsx(
            /^(\+\+|\+ | \+)/.test(l) ? "text-emerald-300" : /^(--|- | -)/.test(l) ? "text-red-300" : l.startsWith("@@") ? "text-accent" : "text-[#b4b4c4]",
          )}
        >
          {l || " "}
        </div>
      ))}
    </div>
  )
}

export function PatchView({
  files,
  head,
  empty,
  layout,
  source,
  onOpenFile,
}: {
  files: FileDiff[]
  head?: ReactNode
  empty: string
  layout: Layout
  source?: CommentSource | undefined
  onOpenFile?: ((f: FileDiff) => void) | undefined
}) {
  const [folded, setFolded] = useState<Record<string, boolean>>({})
  const refs = useRef<(HTMLDivElement | null)[]>([])
  const [sel, setSel] = useState<{ file: number; anchor: number; cursor: number } | null>(null)
  const dragging = useRef(false)
  const comments = useContext(CommentsContext)
  const [me] = useState(() => ({}))
  if (!comments) source = undefined
  const [forFiles, setForFiles] = useState(files)
  if (forFiles !== files) {
    setForFiles(files)
    setSel(null)
  }
  const commentOn = (k: number, from: number, to: number) => {
    const f = files[k]
    if (!f || !source || !comments) return
    const rows = diffRows(f).slice(Math.min(from, to), Math.max(from, to) + 1)
    comments.open(
      commentLines(
        f,
        source,
        rows.filter((r) => r.line >= 0),
      ),
    )
    setSel(null)
  }
  const { pick, pickOwner } = comments ?? {}
  useEffect(() => {
    if (pick) pick(me, sel ? () => commentOn(sel.file, sel.anchor, sel.cursor) : null)
  })
  useEffect(() => () => pick?.(me, null), [pick, me])
  if (sel && pickOwner && pickOwner !== me) setSel(null)
  useEffect(() => {
    const up = () => void (dragging.current = false)
    window.addEventListener("mouseup", up)
    return () => window.removeEventListener("mouseup", up)
  }, [])
  const onLine = (k: number, i: number, how: PickHow) => {
    if (how === "enter") {
      if (dragging.current) setSel((s) => (s && s.file === k ? { ...s, cursor: i } : s))
    } else if (how === "shift") {
      setSel((s) => (s && s.file === k ? { ...s, cursor: i } : { file: k, anchor: i, cursor: i }))
    } else {
      dragging.current = true
      setSel({ file: k, anchor: i, cursor: i })
    }
  }
  const chosen = useMemo(() => {
    if (!sel) return null
    const set = new Set<number>()
    for (let i = Math.min(sel.anchor, sel.cursor); i <= Math.max(sel.anchor, sel.cursor); i++) set.add(i)
    return set
  }, [sel])
  return (
    <div className="min-w-full">
      {head}
      {!files.length && <div className="px-1.5 text-faint">{empty}</div>}
      {files.length > 1 && (
        <div className="mb-2 px-1.5">
          <div className="text-faint">
            {files.length} files changed, <span className="text-emerald-400">+{files.reduce((a, f) => a + f.adds, 0)}</span>{" "}
            <span className="text-red-400">−{files.reduce((a, f) => a + f.dels, 0)}</span>
          </div>
          {numbered(files).map(({ item: f, n: i }) => (
            <div key={i} className="flex cursor-pointer gap-2 hover:bg-white/5" onClick={() => refs.current[i]?.scrollIntoView({ block: "start" })}>
              <span className="min-w-0 flex-1 truncate text-muted">{fileLabel(f)}</span>
              <span className="shrink-0 text-emerald-400">+{f.adds}</span>
              <span className="w-[6ch] shrink-0 text-red-400">−{f.dels}</span>
            </div>
          ))}
        </div>
      )}
      {files.map((f, i) => {
        const k = `${i}:${f.path}`
        const fold = folded[k] ?? f.adds + f.dels > 1500
        return (
          <div key={k} ref={(el) => void (refs.current[i] = el)} data-file={f.path}>
            <div
              data-file-head
              onClick={() => setFolded((s) => ({ ...s, [k]: !fold }))}
              className="sticky top-[-6px] z-10 flex cursor-pointer gap-2 border-y border-line bg-panel-2 px-1.5"
            >
              <span className="text-faint">{fold ? "▶" : "▼"}</span>
              <span className="min-w-0 flex-1 truncate text-fg">{fileLabel(f)}</span>
              <span className="shrink-0 text-emerald-400">+{f.adds}</span>
              <span className="shrink-0 text-red-400">−{f.dels}</span>
              {onOpenFile && f.newPath !== null && (
                <button
                  tabIndex={-1}
                  title="Open in the Code tab"
                  aria-label={`Open ${f.path} in the Code tab`}
                  onClick={(e) => {
                    e.stopPropagation()
                    onOpenFile(f)
                  }}
                  className="shrink-0 text-faint hover:text-fg"
                >
                  <FileCode size={12} />
                </button>
              )}
            </div>
            {!fold && (
              <div className={clsx("py-0.5", layout === "split" ? "w-full" : "w-max min-w-full")}>
                {f.binary ? (
                  <div className="px-1.5 text-muted">Binary file</div>
                ) : f.combined || !f.hunks.length ? (
                  <RawDiff file={f} />
                ) : (
                  <DiffLines
                    file={f}
                    layout={layout}
                    source={source}
                    chosen={sel?.file === i ? chosen : null}
                    pick={source ? "numbers" : null}
                    onLine={(row, how) => onLine(i, row, how)}
                    onComment={(row) => (sel?.file === i && chosen?.has(row) ? commentOn(i, sel.anchor, sel.cursor) : commentOn(i, row, row))}
                  />
                )}
              </div>
            )}
          </div>
        )
      })}
    </div>
  )
}

export function PatchBox({ patch, empty }: { patch: string; empty: string }) {
  const files = useMemo(() => parseDiff(patch), [patch])
  return (
    <div className="max-h-[480px] overflow-auto rounded-md border border-line bg-bg py-1.5 font-mono text-[12px] leading-[18px]">
      <PatchView files={files} empty={empty} layout="unified" />
    </div>
  )
}

export const branchSource = (base: string | null | undefined): CommentSource => ({
  key: "branch",
  label: base ? `the branch's changes against ${base}, uncommitted ones too` : "the branch's changes",
})

export function BranchHead({ diff }: { diff: DiffResult }) {
  return (
    <div className="mb-2 px-1.5">
      {diff.merge_base && (
        <div className="text-faint">
          From {diff.merge_base.slice(0, 8)} on {diff.base}
          {diff.branch ? `: the commits on ${diff.branch} (the task has no worktree)` : ", with uncommitted changes"}
        </div>
      )}
      {diff.commits?.trim() && <div className="mt-1 whitespace-pre-wrap text-muted">{diff.commits.trim()}</div>}
      {diff.patch?.includes("\n… [truncated") && <div className="mt-1 text-amber-300">The diff is too big to show all of it.</div>}
    </div>
  )
}

export function BranchView({ diff, layout }: { diff: DiffResult | null; layout: Layout }) {
  const files = useMemo(() => parseDiff(diff?.patch ?? ""), [diff])
  const source = useMemo(() => branchSource(diff?.base), [diff?.base])
  if (!diff) return null
  if (!diff.available) return <Note error>Diff unavailable: {diff.reason}</Note>
  return <PatchView files={files} layout={layout} source={source} empty="No changes yet." head={<BranchHead diff={diff} />} />
}

export function LayoutToggle({ layout, onToggle }: { layout: Layout; onToggle: () => void }) {
  return (
    <span className="flex gap-0.5" title="Unified or split diffs (|)">
      {(["unified", "split"] as Layout[]).map((l) => (
        <button
          key={l}
          tabIndex={-1}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => l !== layout && onToggle()}
          className={clsx("rounded px-1", l === layout ? "bg-white/10 text-fg" : "text-faint hover:text-muted")}
        >
          {l}
        </button>
      ))}
    </span>
  )
}

export function Note({ children, error }: { children: ReactNode; error?: boolean }) {
  return <div className={clsx("px-1.5 text-[12px]", error ? "text-red-400" : "text-muted")}>{children}</div>
}
