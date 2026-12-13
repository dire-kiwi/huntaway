import { useAtom, useAtomSet, useAtomValue } from "@effect/atom-react"
import { query, runningAgentSteers, type HostTask as Task } from "@huntaway/client"
import { TaskId, type DiffResult, type GitFile, type GitTree } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Atom } from "effect/reactivity"
import { ChevronDown, ChevronRight, Copy, FileCode, Loader2, MessageSquare, X } from "lucide-react"
import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react"
import { exitError, useAction } from "../../state/mutation"
import { after } from "../../state/timers"
import { useVisible } from "../../state/visibility"
import { codeState, FileTree, goTo, TreeSplit, useTreePane } from "../code/FileTree"
import { ancestors, buildTree, rows } from "../code/tree"
import { Button, copyText, IconButton, Loading, resultValue, useConfirm } from "../ui"
import { toJson } from "../ui/json"
import { CommentsContext, type CommentsApi } from "./DiffLines"
import { parseDiff, type FileDiff } from "./diffs"
import { BranchHead, branchSource, layoutAtom, LayoutToggle, Note, PatchView } from "./git/Patches"
import {
  clearReview,
  dropDraft,
  editComment,
  lineRange,
  openDraft,
  removeComments,
  sendComments,
  useReview,
  type CommentLines,
  type Review,
} from "./lineComments"

function useKept<T>(value: T): T {
  const [kept, setKept] = useState<{ readonly raw: T; readonly value: T }>({ raw: value, value })
  if (kept.raw === value) return kept.value
  if (kept.value !== undefined && value !== undefined && toJson(kept.value) === toJson(value)) return kept.value
  setKept({ raw: value, value })
  return value
}

function firstChange(f: FileDiff): number | null {
  const h = f.hunks[0]
  if (!h) return null
  const i = h.lines.findIndex((l) => l.kind !== " ")
  return h.lines.slice(Math.max(0, i)).find((l) => l.new !== undefined)?.new ?? Math.max(1, h.newStart)
}

interface ChangesPlace {
  readonly at: string | null
  readonly closed: ReadonlySet<string>
}
const START: ChangesPlace = { at: null, closed: new Set() }
const changesState = Atom.family((_key: string) => Atom.make(START).pipe(Atom.keepAlive))

const asChanged = (f: FileDiff): GitFile => ({
  path: f.path,
  orig_path: f.oldPath !== f.newPath ? f.oldPath : null,
  x: f.oldPath === null ? "A" : f.newPath === null ? "D" : f.oldPath !== f.newPath ? "R" : "M",
  y: " ",
})

export function ChangesView({ task, onShowCode }: { task: Task; onShowCode: () => void }) {
  return <ChangesTree key={`${task.host_id}:${task.id}`} task={task} onShowCode={onShowCode} />
}

function ChangesTree({ task, onShowCode }: { task: Task; onShowCode: () => void }) {
  const [h, id] = [task.host_id, task.id]
  const visible = useVisible()
  const result = useAtomValue(query("git.taskDiff", h, { id: TaskId.make(id) }, { refresh: visible ? "4 seconds" : undefined, focus: true }))
  const diff = useKept(resultValue(result))
  const files = useMemo(() => parseDiff(diff?.patch ?? ""), [diff])
  const byPath = useMemo(() => new Map(files.map((f) => [f.path, f])), [files])
  const unread = useMemo(() => new Set((diff?.untracked ?? []).filter((p) => !byPath.has(p))), [diff, byPath])
  const paths = useMemo(() => [...files.map((f) => f.path), ...unread], [files, unread])
  const tree = useMemo<GitTree>(() => ({ available: true, files: paths, folder: null, truncated: false }), [paths])
  const changed = useMemo(() => [...files.map(asChanged), ...[...unread].map((path) => ({ path, orig_path: null, x: "A", y: " " }))], [files, unread])
  const cut = diff?.patch?.includes("\n… [truncated") ?? false
  const [{ at, closed }, setPlace] = useAtom(changesState(`${h}:${id}`))
  const open = useMemo(() => new Set(paths.flatMap(ancestors).filter((f) => !closed.has(f))), [paths, closed])
  const order = useMemo(
    () =>
      rows(buildTree(paths, null), new Set(paths.flatMap(ancestors)))
        .filter((r) => r.kind === "file")
        .map((r) => r.path),
    [paths],
  )
  const file = at === null ? undefined : byPath.get(at)
  const unreadAt = at !== null && unread.has(at) ? at : null
  const pickedPath = file?.path ?? unreadAt
  const shownFiles = useMemo(() => (file ? [file] : files), [file, files])
  const [layout, setLayout] = useAtom(layoutAtom)
  const toggleLayout = () => setLayout(layout === "split" ? "unified" : "split")
  const source = useMemo(() => branchSource(diff?.base), [diff?.base])
  const setCode = useAtomSet(codeState(`${h}:${id}`))
  const openPath = (path: string, line: number | null) => {
    setCode((s) => goTo(s, { path, line }))
    onShowCode()
  }
  const openInCode = (f: FileDiff) => openPath(f.path, firstChange(f))

  const { root, filterRef, narrow, treeShown, setTreeShown, focusView, askFind } = useTreePane(true)
  const scroller = useRef<HTMLDivElement>(null)
  const [flash, setFlash] = useState<string | null>(null)
  useEffect(() => (flash ? after("4 seconds", () => setFlash(null)) : undefined), [flash])
  const pickFile = (path: string | null) => {
    setPlace((p) => ({ ...p, at: path }))
    focusView()
    if (path !== null) setTreeShown(false)
    scroller.current?.scrollTo({ top: 0 })
  }

  const review = useReview(h, id)
  const [focusDraft, setFocusDraft] = useState<{ id: string } | null>(null)
  const picked = useRef<{ owner: object; comment: () => void } | null>(null)
  const [pickOwner, setPickOwner] = useState<object | null>(null)
  const pickLines = useCallback((owner: object, comment: (() => void) | null) => {
    if (comment) picked.current = { owner, comment }
    else if (picked.current?.owner === owner) picked.current = null
    else return
    setPickOwner(comment ? owner : null)
  }, [])
  const comments = useMemo<CommentsApi>(
    () => ({
      hostId: h,
      taskId: id,
      review,
      focus: focusDraft,
      open: (lines) => lines && setFocusDraft({ id: openDraft(h, id, lines) }),
      edit: (c) => {
        const draftId = editComment(h, id, c)
        if (draftId) setFocusDraft({ id: draftId })
      },
      done: () => {
        setFocusDraft(null)
        focusView()
      },
      pickOwner,
      pick: pickLines,
    }),
    [h, id, review, focusDraft, focusView, pickOwner, pickLines],
  )

  const [jump, setJump] = useState<string | null>(null)
  const jumpNow = useEffectEvent(() => {
    if (!jump) return
    const el = root.current?.querySelector(`[data-comment="${CSS.escape(jump)}"]`)
    if (!el) return
    el.scrollIntoView({ block: "center" })
    setJump(null)
  })
  useEffect(() => jumpNow())
  useEffect(() => (jump ? after("3 seconds", () => setJump(null)) : undefined), [jump])
  const { ask, dialog } = useConfirm()
  const discardReview = () =>
    ask({
      title: "Discard the comments",
      body: `Throw away ${review.comments.length + review.drafts.length === 1 ? "the comment for the agent, which hasn't" : "all the comments for the agent that haven't"} been sent?`,
      action: "Discard",
      danger: true,
      onConfirm: () => clearReview(h, id),
    })

  const onKey = (e: ReactKeyboardEvent) => {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement || e.metaKey || e.ctrlKey || e.altKey) return
    if (dialog || (e.target instanceof Element && e.target.closest("[data-modal]"))) return
    const step = (by: number) => {
      const i = at === null ? -1 : order.indexOf(at)
      const next = order[Math.max(0, Math.min(order.length - 1, i < 0 ? (by > 0 ? 0 : order.length - 1) : i + by))]
      if (next !== undefined) pickFile(next)
    }
    const keys: Record<string, () => void> = {
      t: askFind,
      j: () => step(1),
      k: () => step(-1),
      "|": toggleLayout,
      n: () =>
        picked.current
          ? picked.current.comment()
          : setFlash("Pick lines by their numbers first (drag or shift-click for more), or use a line's comment button"),
      Escape: () => pickFile(null),
    }
    const run = keys[e.key]
    if (!run || (e.key === "Escape" && at === null)) return
    e.preventDefault()
    e.stopPropagation()
    run()
  }

  return (
    <div
      ref={root}
      tabIndex={-1}
      data-own-keys
      onKeyDown={onKey}
      onMouseDownCapture={(e) => {
        if (!(e.target instanceof Element && e.target.closest("input, textarea, [data-modal], [role^=menu]"))) focusView()
      }}
      className="flex h-full min-h-0 flex-col outline-none"
      data-testid="changes-view"
    >
      <CommentsContext.Provider value={comments}>
        <div className="flex min-h-0 flex-1">
          <TreeSplit
            narrow={narrow}
            treeShown={treeShown}
            onShowTree={() => {
              setTreeShown(true)
              focusView()
            }}
            tree={
              <>
                {cut && (
                  <div className="shrink-0 border-b border-line px-3 py-1.5 text-[11.5px] text-amber-300" role="note">
                    The diff is too big to read whole: the files after its first 2 MB aren&apos;t listed.
                  </div>
                )}
                <Loading result={result}>
                  {(d: DiffResult) =>
                    d.available ? (
                      <FileTree
                        tree={tree}
                        changed={changed}
                        open={open}
                        at={at}
                        filterRef={filterRef}
                        showIgnored={false}
                        empty="No changes yet."
                        onOpen={(p) => pickFile(p)}
                        onToggle={(f) =>
                          setPlace((p) => {
                            const next = new Set(p.closed)
                            if (!next.delete(f)) next.add(f)
                            return { ...p, closed: next }
                          })
                        }
                      />
                    ) : (
                      <div className="p-3 text-[12.5px] text-muted">No changes to show: {d.reason ?? "not a git repository"}.</div>
                    )
                  }
                </Loading>
              </>
            }
            header={
              <>
                {pickedPath !== null ? (
                  <>
                    <button
                      className="shrink-0 text-[12px] text-muted hover:text-fg hover:underline"
                      onClick={() => pickFile(null)}
                      title="All the changes (Esc)"
                    >
                      All changes
                    </button>
                    <span className="shrink-0 px-1 text-faint">/</span>
                    <span className="min-w-0 flex-1 truncate font-mono text-[12px] text-fg" title={pickedPath} data-testid="changes-path">
                      {pickedPath}
                    </span>
                    {file && (
                      <span className="shrink-0 px-1 font-mono text-[11px]">
                        <span className="text-emerald-400">+{file.adds}</span> <span className="text-red-400">−{file.dels}</span>
                      </span>
                    )}
                    <IconButton title="Copy the path" onClick={() => copyText(pickedPath)}>
                      <Copy size={13} />
                    </IconButton>
                    {(file ? file.newPath !== null : true) && (
                      <IconButton title="Open in the Code tab" onClick={() => (file ? openInCode(file) : openPath(pickedPath, null))}>
                        <FileCode size={14} />
                      </IconButton>
                    )}
                  </>
                ) : (
                  <span className="min-w-0 flex-1 truncate text-[12px] text-muted">
                    {diff?.available
                      ? `${paths.length}${cut ? "+" : ""} file${paths.length === 1 ? "" : "s"} changed${diff.base ? ` against ${diff.base}` : ""}`
                      : "Changes"}
                  </span>
                )}
                <span className="shrink-0 font-mono text-[11px]">
                  <LayoutToggle layout={layout} onToggle={toggleLayout} />
                </span>
              </>
            }
            body={
              <div ref={scroller} className="@container min-h-0 flex-1 overflow-auto bg-bg py-1.5 font-mono text-[12px] leading-[18px]">
                {diff && !diff.available ? (
                  <Note error>Diff unavailable: {diff.reason}</Note>
                ) : unreadAt !== null ? (
                  <div className="px-1.5 font-sans text-[13px] text-muted">
                    A new file. Its contents aren&apos;t in the diff, which reads only the first 50 new files and its first 2 MB:{" "}
                    <button className="text-accent hover:underline" onClick={() => openPath(unreadAt, null)}>
                      open it in the Code tab
                    </button>{" "}
                    to see it.
                  </div>
                ) : (
                  diff && (
                    <PatchView
                      files={shownFiles}
                      layout={layout}
                      source={source}
                      empty="No changes yet."
                      head={!file && <BranchHead diff={diff} />}
                      onOpenFile={openInCode}
                    />
                  )
                )}
              </div>
            }
          />
        </div>
        <ReviewBar
          task={task}
          review={review}
          onJump={(c, anchorId) => {
            pickFile(byPath.has(c.path) ? c.path : null)
            setJump(anchorId)
          }}
          onDiscard={discardReview}
          onError={setFlash}
        />
        {flash && (
          <div className="shrink-0 border-t border-line px-3 py-1 text-[11.5px] text-muted" role="status">
            {flash}
          </div>
        )}
      </CommentsContext.Provider>
      {dialog}
    </div>
  )
}

function ReviewBar({
  task,
  review,
  onJump,
  onDiscard,
  onError,
}: {
  task: Task
  review: Review
  onJump: (c: CommentLines, anchorId: string) => void
  onDiscard: () => void
  onError: (text: string) => void
}) {
  const [open, setOpen] = useState(false)
  const [{ busy: sending }, run] = useAction()
  const { comments, drafts } = review
  if (!comments.length && !drafts.length) return null
  const queue = task.running && (!runningAgentSteers(task) || !!task.queued_message)
  const send = () =>
    void run(sendComments(task, comments)).then((exit) => {
      const failed = exitError(exit)
      if (failed !== null) onError(`Couldn't send the comments: ${failed}`)
      else setOpen(false)
    })
  const unfinished = drafts.filter((d) => !d.of)
  return (
    <div className="shrink-0 border-t border-line font-sans text-[12px]" data-review>
      {open && (
        <div className="max-h-48 overflow-y-auto border-b border-line py-1">
          {[
            ...comments.map((c) => ({ c, anchor: c.id, draft: drafts.some((d) => d.of === c.id) })),
            ...unfinished.map((d) => ({ c: d, anchor: d.id, draft: true })),
          ].map(({ c, anchor, draft }) => (
            <div key={anchor} className="group flex items-baseline gap-2 px-3 py-0.5 hover:bg-white/[0.04]">
              <button
                tabIndex={-1}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => onJump(c, anchor)}
                className="flex min-w-0 flex-1 items-baseline gap-2 text-left"
              >
                <span className="shrink-0 font-mono text-[11.5px] text-muted">
                  {c.path}, {lineRange(c)}
                </span>
                <span className="shrink-0 text-[11px] text-faint">{c.source}</span>
                <span className={clsx("min-w-0 truncate", draft ? "text-amber-300" : "text-fg")}>
                  {draft ? (c.note.trim() ? `${c.note} (being written)` : "(being written)") : c.note}
                </span>
              </button>
              <button
                tabIndex={-1}
                title="Delete the comment"
                onMouseDown={(e) => e.preventDefault()}
                onClick={() =>
                  anchor === c.id && drafts.some((d) => d.id === c.id) ? dropDraft(task.host_id, task.id, c.id) : removeComments(task.host_id, task.id, [c.id])
                }
                className="shrink-0 self-center rounded text-faint opacity-0 group-hover:opacity-100 hover:text-red-300"
              >
                <X size={12} />
              </button>
            </div>
          ))}
        </div>
      )}
      <div className="flex h-8 items-center gap-2 px-2">
        <button
          tabIndex={-1}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => setOpen(!open)}
          className="flex items-center gap-1.5 text-muted hover:text-fg"
        >
          {open ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
          <MessageSquare size={12} className="text-accent" />
          {comments.length ? `${comments.length} comment${comments.length === 1 ? "" : "s"} for the agent` : "No comments added yet"}
          {unfinished.length > 0 && <span className="text-amber-300">· {unfinished.length} being written</span>}
        </button>
        <span className="truncate text-[11px] text-faint">also in the thread&apos;s composer, to send with a message</span>
        <div className="ml-auto flex shrink-0 items-center gap-1.5">
          <Button size="sm" onMouseDown={(e) => e.preventDefault()} onClick={onDiscard}>
            Discard
          </Button>
          <Button
            size="sm"
            variant="primary"
            disabled={!comments.length || sending}
            title={queue ? "Queued: the agent gets them when it finishes" : "Sends them to the agent as one message"}
            onMouseDown={(e) => e.preventDefault()}
            onClick={send}
          >
            {sending && <Loader2 size={12} className="animate-spin" />}
            {queue ? "Queue for the agent" : "Send to the agent"}
          </Button>
        </div>
      </div>
    </div>
  )
}
