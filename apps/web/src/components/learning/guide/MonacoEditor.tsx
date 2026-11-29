// HE-137: the editor of a guide's `editor` block (docs/plan/16-learning.md, "Editors and files"): Monaco on the file's
// model, with the host's language server for its language (`lsp.ts`). What is typed is kept as the user's own copy a
// moment after they stop (`learning.saveFile`: never the file itself), and Reset drops it. A definition in another
// file is shown in the same editor, read-only, with a way back. Loaded as a chunk of its own (`EditorBlock.tsx`).
import { callRpc } from "@huntaway/client"
import { GUIDE_QUOTE_MAX, type EditorBlock as EditorSpec, type GuideFile } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Exit } from "effect"
import { ArrowLeft, ListChecks, Loader2, Maximize2, MessageCircleQuestion, Minimize2, RotateCcw } from "lucide-react"
import { useEffect, useRef, useState, useSyncExternalStore } from "react"
import { exitError, runExit } from "../../../state/mutation"
import { after } from "../../../state/timers"
import { IconButton } from "../../ui"
import { useGuide } from "./context"
import { EditorFrame, LINE, PADDING, rowsOf } from "./EditorBlock"
import { enter, serverOf, type LspStatus } from "./lsp"
import { applyTheme, editor, lineOf, modelFor, modelRead, onOpen, putBack, wasKept, wasTyped } from "./monaco"

const FONT = '"JetBrains Mono Variable", "Symbols Nerd Font Mono", monospace'
/** How long after the last key what was typed is kept. */
const SAVE_AFTER = "700 millis"

type Server = NonNullable<ReturnType<typeof serverOf>>["session"]

const noServer = (): (() => void) => () => {}
const noStatus = (): LspStatus | null => null

/** How the file's language server stands, said small beside its name. */
function ServerStatus({ server }: { server: Server | null }) {
  const status = useSyncExternalStore(server?.subscribe ?? noServer, server?.current ?? noStatus)
  if (server === null || status === null) return null
  if (status.state === "ready")
    return (
      <span
        className="flex items-center gap-1 text-[10.5px] text-faint"
        title={`${status.name} is running on the host: hover a name, or Ctrl+click it for its definition`}
      >
        <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" /> {status.name}
      </span>
    )
  if (status.state === "connecting")
    return (
      <span className="flex items-center gap-1 text-[10.5px] text-faint" title="Starting the language server on the host">
        <Loader2 size={10} className="animate-spin" /> language server
      </span>
    )
  if (status.state === "none")
    return (
      <span className="text-[10.5px] text-faint" title={status.reason}>
        no language server
      </span>
    )
  return (
    <button
      type="button"
      className="text-[10.5px] text-amber-300 hover:underline"
      title={`${status.reason}. Click to start it again.`}
      onClick={() => server.again()}
    >
      language server stopped
    </button>
  )
}

/** An editor as it's made: Monaco's, and its file's model. */
interface Made {
  readonly instance: editor.IStandaloneCodeEditor
  readonly own: editor.ITextModel
}

export default function MonacoEditor({ spec, file, block }: { spec: EditorSpec; file: GuideFile; block: number | null }) {
  const { at, canAsk, setDraft } = useGuide()
  const box = useRef<HTMLDivElement>(null)
  const view = useRef<Made | null>(null)
  // The same, as state: what follows the editor being made (its lines' marks, whether it can be typed in).
  const [made, setMade] = useState<Made | null>(null)
  const [server, setServer] = useState<Server | null>(null)
  const [edited, setEdited] = useState(file.edited)
  /** Another file shown for now (where a definition led), by its path on the host. */
  const [elsewhere, setElsewhere] = useState<string | null>(null)
  const [tall, setTall] = useState(false)
  const [lines, setLines] = useState(() => file.content.split("\n").length)
  const [error, setError] = useState<string | null>(null)
  // Without the subject's thread there is nowhere to keep a copy.
  const typing = !spec.readonly && canAsk
  const { host, subject } = at
  const { uri, language } = file
  const { root, path } = spec.file
  const first = spec.lines?.start ?? null
  const last = spec.lines?.end ?? null
  // The file as read when this editor was made. Its model is given that text once, when the editor is first made, and
  // never after: the effect below can run again with the editor still there, long after the user typed over it.
  const read = useRef({ content: file.content, taken: false })
  // Whether it can be typed in, as it is now, for the editor's own listeners.
  const types = useRef(typing)
  useEffect(() => {
    types.current = typing
  }, [typing])

  useEffect(() => {
    const el = box.current
    if (el === null) return undefined
    enter({ host, subject })
    applyTheme()
    // Its file's model, with the file as just read, the first time; what was typed in it before (on a page left a
    // moment ago) and isn't kept yet stays (`waits`). Made again later, the model is as the user has it.
    const text = { uri, language, content: read.current.content }
    const { model: own, waits } = read.current.taken ? { model: modelFor(text), waits: false } : modelRead(text)
    read.current.taken = true
    const instance = editor.create(el, {
      model: own,
      readOnly: !types.current,
      automaticLayout: true,
      fontFamily: FONT,
      fontSize: 12.5,
      lineHeight: LINE,
      lineNumbersMinChars: 3,
      minimap: { enabled: false },
      scrollBeyondLastLine: false,
      folding: false,
      glyphMargin: false,
      overviewRulerLanes: 0,
      stickyScroll: { enabled: false },
      renderLineHighlight: "line",
      // Hovers and completions aren't cut off at the editor's edge, and the page scrolls on once the editor is at its end.
      fixedOverflowWidgets: true,
      scrollbar: { alwaysConsumeMouseWheel: false, verticalScrollbarSize: 10, horizontalScrollbarSize: 10 },
      padding: { top: PADDING, bottom: PADDING },
    })
    view.current = { instance, own }
    setMade({ instance, own })
    setLines(own.getLineCount())
    const used = serverOf({ host, subject }, language)
    setServer(used?.session ?? null)
    const offOpen = onOpen(instance, (target, where) => {
      const model = editor.getModel(target)
      if (model === null) return false
      instance.setModel(model)
      instance.updateOptions({ readOnly: true })
      const line = lineOf(where)
      if (line !== null) {
        instance.setPosition({ lineNumber: line, column: 1 })
        instance.revealLineInCenter(line)
      }
      // Named as its own file is, from the same folder, where it's in it.
      const folder = own.uri.path.endsWith(path) ? own.uri.path.slice(0, own.uri.path.length - path.length) : null
      setElsewhere(folder !== null && target.path.startsWith(folder) ? target.path.slice(folder.length) : target.path)
      return true
    })
    // What was typed in its own file is kept a moment after the last key.
    const pending: { cancel: (() => void) | null } = { cancel: null }
    const save = () => {
      pending.cancel = null
      const version = own.getVersionId()
      void runExit(callRpc(host, "learning.saveFile", { id: subject, file: { root, path }, content: own.getValue() })).then((exit) => {
        if (Exit.isSuccess(exit)) {
          wasKept(own, version)
          setEdited(exit.value.edited)
          setError(null)
        } else setError(exitError(exit) ?? "Your copy wasn't kept")
      })
    }
    const typed = own.onDidChangeContent(() => {
      setLines(own.getLineCount())
      // The file's text put in it (read again, or reset) isn't the user's to keep.
      if (!types.current || !wasTyped(own)) return
      pending.cancel?.()
      pending.cancel = after(SAVE_AFTER, save)
    })
    // What was typed before this editor was there (on a page left a moment ago) isn't known to be kept: kept now, which
    // also says whether it's a copy.
    if (waits && types.current) save()
    return () => {
      // What waits to be kept is kept now.
      if (pending.cancel !== null) {
        pending.cancel()
        save()
      }
      typed.dispose()
      offOpen()
      used?.release()
      instance.dispose()
      view.current = null
      setMade(null)
    }
    // Not its lines, nor whether it can be typed in: those change with the guide (published again with other lines, or
    // read-only) while the editor, and what the user typed in it, stay.
  }, [host, subject, uri, language, root, path])

  // Whether it can be typed in: not while it shows another file, where a definition led.
  useEffect(() => {
    made?.instance.updateOptions({ readOnly: !typing || elsewhere !== null })
  }, [made, typing, elsewhere])

  // The lines the guide is about, marked, and the editor opened on them (again when it comes back from another file).
  const home = elsewhere === null
  useEffect(() => {
    if (made === null || !home || first === null || last === null) return undefined
    const marks = made.instance.createDecorationsCollection([
      { range: { startLineNumber: first, startColumn: 1, endLineNumber: last, endColumn: 1 }, options: { isWholeLine: true, className: "guide-lines" } },
    ])
    made.instance.revealLineNearTop(Math.max(1, first - 1), editor.ScrollType.Immediate)
    return () => marks.clear()
  }, [made, home, first, last])

  const back = () => {
    const now = view.current
    if (now === null) return
    now.instance.setModel(now.own)
    setElsewhere(null)
  }
  const reset = () => {
    void runExit(callRpc(host, "learning.resetFile", { id: subject, file: { root, path } })).then((exit) => {
      if (!Exit.isSuccess(exit)) return setError(exitError(exit) ?? "Your copy wasn't dropped")
      // Its text is the file's again.
      if (view.current !== null) putBack(view.current.own, exit.value.content)
      setEdited(false)
      return setError(null)
    })
  }
  /** Asks about what is selected in it (or the lines it's about), under this block. */
  const ask = (text?: string) => {
    const now = view.current
    const selection = now?.instance.getSelection() ?? null
    const picked = now !== null && selection !== null && !selection.isEmpty()
    const quote = picked ? now.own.getValueInRange(selection).slice(0, GUIDE_QUOTE_MAX) : ""
    // A selection that ends at the start of a line doesn't take that line in.
    const end = picked
      ? selection.endColumn === 1 && selection.endLineNumber > selection.startLineNumber
        ? selection.endLineNumber - 1
        : selection.endLineNumber
      : last
    setDraft({ block, quote, file: { root, path }, start: (picked ? selection.startLineNumber : first) ?? undefined, end: end ?? undefined, text })
  }

  const rows = rowsOf(spec, lines, tall)
  return (
    <EditorFrame
      spec={spec}
      block={block}
      shown={elsewhere}
      status={<ServerStatus server={server} />}
      actions={
        <>
          {elsewhere !== null && (
            <button type="button" className="flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-accent hover:bg-white/5" onClick={back}>
              <ArrowLeft size={11} /> Back to {path.slice(path.lastIndexOf("/") + 1)}
            </button>
          )}
          {elsewhere === null && edited && (
            <>
              <span
                className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10.5px] text-amber-300"
                title="You changed it: your copy is kept for this subject, and the file itself is as it was"
              >
                your copy
              </span>
              <IconButton className="h-6 w-6" title="Reset: drop your copy, and show the file as it is" onClick={reset}>
                <RotateCcw size={12} />
              </IconButton>
              {canAsk && (
                <IconButton className="h-6 w-6" title="Ask the subject's agent to check what you changed" onClick={() => ask("Check my work on this file.")}>
                  <ListChecks size={13} />
                </IconButton>
              )}
            </>
          )}
          {elsewhere === null && canAsk && (
            <IconButton className="h-6 w-6" title="Ask about this file, or the lines selected in it" onClick={() => ask()}>
              <MessageCircleQuestion size={13} />
            </IconButton>
          )}
          <IconButton className="h-6 w-6" title={tall ? "Smaller" : "Taller"} onClick={() => setTall(!tall)}>
            {tall ? <Minimize2 size={12} /> : <Maximize2 size={12} />}
          </IconButton>
        </>
      }
    >
      <div ref={box} className={clsx("w-full", !typing && "guide-readonly")} style={{ height: rows * LINE + PADDING * 2 }} data-testid="guide-editor" />
      {error !== null && <div className="border-t border-line px-3 py-1.5 text-[12px] text-red-400">{error}</div>}
    </EditorFrame>
  )
}
