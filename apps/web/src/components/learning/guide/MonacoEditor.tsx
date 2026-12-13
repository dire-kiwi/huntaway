import { callRpc, hostSocketUrl } from "@huntaway/client"
import {
  GUIDE_QUOTE_MAX,
  HostId,
  languageOf,
  languageServerFor,
  LSP_PING,
  type EditorBlock as EditorSpec,
  type GuideFile,
  type GuideFileRef,
  type LanguageServerTicket,
} from "@huntaway/contracts"
import { clsx } from "clsx"
import { Effect, Exit } from "effect"
import { ArrowLeft, ListChecks, Loader2, Maximize2, MessageCircleQuestion, Minimize2, RotateCcw } from "lucide-react"
import { editor, Uri, type IPosition, type IRange } from "./monaco"
import { MonacoLspClient } from "monaco-lsp-client"
import { useEffect, useRef, useState, useSyncExternalStore } from "react"
import { errorText, exitError, isTagged, runExit } from "../../../state/mutation"
import { after, every } from "../../../state/timers"
import { fieldsOf, listOf, stringOf as textOf } from "../../task/thread/fields"
import { IconButton, parseJson, toJson } from "../../ui"
import { EditorFrame, LINE, PADDING, rowsOf, useGuide, type Workspace } from "./EditorBlock"

const LANG_MAP: Record<string, string> = { typescriptreact: "typescript", javascriptreact: "javascript", shellscript: "shell" }
const monacoLanguage = (language: string | null) => (language ? (LANG_MAP[language] ?? language) : "plaintext")
const colour = (name: string, stock: string) => {
  const v = getComputedStyle(document.documentElement).getPropertyValue(`--color-${name}`).trim()
  return /^#[0-9a-f]{6}$/i.test(v) ? v : stock
}

function applyTheme(): void {
  const [bg, panel, line, accent] = [colour("bg", "#0b0b0e"), colour("panel-2", "#16161d"), colour("line-strong", "#33333f"), colour("accent", "#7c7cf8")]
  editor.defineTheme("huntaway", {
    base: "vs-dark",
    inherit: true,
    rules: [],
    colors: {
      "editor.background": bg,
      "editor.foreground": colour("fg", "#e6e6ec"),
      "editorGutter.background": bg,
      "editorLineNumber.foreground": colour("faint", "#6b6b7b"),
      "editorLineNumber.activeForeground": colour("muted", "#9a9aab"),
      "editor.lineHighlightBackground": "#ffffff08",
      "editor.lineHighlightBorder": "#00000000",
      "editorCursor.foreground": accent,
      "editor.selectionBackground": `${accent}55`,
      "editor.inactiveSelectionBackground": `${accent}33`,
      "editorWidget.background": panel,
      "editorWidget.border": line,
      "editorHoverWidget.background": panel,
      "editorHoverWidget.border": line,
      "editorSuggestWidget.background": panel,
      "editorSuggestWidget.border": line,
      "editorSuggestWidget.selectedBackground": `${accent}33`,
      "editorIndentGuide.background1": colour("line", "#24242e"),
      "scrollbarSlider.background": "#ffffff14",
      "scrollbarSlider.hoverBackground": "#ffffff22",
      "scrollbarSlider.activeBackground": "#ffffff33",
      focusBorder: "#00000000",
    },
  })
  editor.setTheme("huntaway")
}

const waiting = new Set<string>()
const now = { reading: false }
const put = (model: editor.ITextModel, content: string) => {
  now.reading = true
  try {
    model.setValue(content)
  } finally {
    now.reading = false
  }
}

function modelFor(file: { readonly uri: string; readonly content: string; readonly language: string | null }): editor.ITextModel {
  const uri = Uri.parse(file.uri)
  const found = editor.getModel(uri)
  if (found !== null) return found
  const made = editor.createModel(file.content, monacoLanguage(file.language), uri)
  made.onWillDispose(() => waiting.delete(uri.toString()))
  return made
}

function modelRead(file: { readonly uri: string; readonly content: string; readonly language: string | null }) {
  const model = modelFor(file)
  const waits = waiting.has(model.uri.toString())
  if (!waits && model.getValue() !== file.content) put(model, file.content)
  return { model, waits }
}

const openers = new Map<editor.ICodeEditor, (file: Uri, at: IRange | IPosition | undefined) => boolean>()
editor.registerEditorOpener({ openCodeEditor: (source, resource, at) => openers.get(source)?.(resource, at) ?? false })
const lineOf = (at: IRange | IPosition | undefined): number | null => (at === undefined ? null : "startLineNumber" in at ? at.startLineNumber : at.lineNumber)

type LspStatus =
  | { readonly state: "connecting" }
  | { readonly state: "ready"; readonly name: string }
  | { readonly state: "none"; readonly reason: string }
  | { readonly state: "closed"; readonly reason: string }
type Message = Readonly<Record<string, unknown>>
type Transport = ConstructorParameters<typeof MonacoLspClient>[0]
type Listener = NonNullable<Parameters<Transport["setListener"]>[0]>
type Wire = Parameters<Listener>[0]
const isWire = (message: object): message is Wire => "jsonrpc" in message
const PLACES = new Set([
  "textDocument/definition",
  "textDocument/typeDefinition",
  "textDocument/implementation",
  "textDocument/declaration",
  "textDocument/references",
])
const stringOf = (x: unknown): string | null => textOf(x) ?? null
const plain = (uri: string): string => Uri.parse(uri).toString(true)

const disposeOf = (value: unknown) => {
  const dispose: unknown = fieldsOf(value)["dispose"]
  if (typeof dispose === "function") Reflect.apply(dispose, value, [])
}

class Client extends MonacoLspClient {
  declare private features: { dispose(): void } | undefined
  protected override createFeatures() {
    return (this.features = super.createFeatures())
  }
  dispose(): void {
    this.features?.dispose()
    const bridge = fieldsOf(Reflect.get(this, "_bridge"))
    const models: unknown = bridge["_managedModels"]
    if (models instanceof Map) for (const managed of models.values()) disposeOf(managed)
    disposeOf(bridge)
  }
}

function refOf(ticket: Pick<LanguageServerTicket, "repo_uri" | "work_uri">, uri: string): GuideFileRef | null {
  const at = plain(uri)
  for (const root of ["work", "repo"] as const) {
    const prefix = `${plain(root === "repo" ? ticket.repo_uri : ticket.work_uri)}/`
    if (at.startsWith(prefix)) return { root, path: at.slice(prefix.length) }
  }
  return null
}

class Session {
  status: LspStatus = { state: "connecting" }
  private readonly watchers = new Set<() => void>()
  private users = 0
  private ticket: LanguageServerTicket | null = null
  private socket: WebSocket | null = null
  private client: Client | null = null
  private listener: Listener | undefined
  private readonly opened = new Map<string, string>()
  private readonly asked = new Map<unknown, string>()
  private whole = false
  private retries = 0
  private gone = false
  private stopPing: (() => void) | undefined
  private stopIdle: (() => void) | undefined
  private stopRetry: (() => void) | undefined
  private stopSteady: (() => void) | undefined
  private readonly at: Workspace
  private readonly language: string
  private readonly forget: () => void

  constructor(at: Workspace, language: string, forget: () => void) {
    this.at = at
    this.language = language
    this.forget = forget
    this.connect()
  }

  readonly subscribe = (watcher: () => void) => {
    this.watchers.add(watcher)
    return () => this.watchers.delete(watcher)
  }
  readonly current = (): LspStatus => this.status

  use(): () => void {
    this.users++
    this.stopIdle?.()
    this.stopIdle = undefined
    let released = false
    return () => {
      if (released) return
      released = true
      if (--this.users === 0) this.stopIdle = after("45 seconds", () => this.end())
    }
  }

  end(): void {
    if (this.gone) return
    this.gone = true
    this.stopIdle?.()
    this.stopRetry?.()
    this.drop()
    this.socket?.close()
    this.socket = null
    this.forget()
  }

  private say(status: LspStatus) {
    this.status = status
    for (const watcher of this.watchers) watcher()
  }

  private connect() {
    this.say({ state: "connecting" })
    const { host, subject } = this.at
    const opening = callRpc(host, "learning.languageServer", { id: subject, language: this.language }).pipe(
      Effect.flatMap((ticket) => Effect.map(hostSocketUrl(HostId.make(host), `/api/lsp/${encodeURIComponent(ticket.ticket)}`), (url) => ({ ticket, url }))),
    )
    void runExit(opening).then((exit) => {
      if (this.gone) return
      if (Exit.isSuccess(exit)) return this.attach(exit.value.ticket, exit.value.url)
      const failure = Exit.findErrorOption(exit)
      const error: unknown = failure._tag === "Some" ? failure.value : null
      if (isTagged(error, "Unavailable") && fieldsOf(error)["what"] === "language server")
        return this.say({ state: "none", reason: stringOf(fieldsOf(error)["reason"]) ?? "This host has no language server for it" })
      return this.retry(errorText(error))
    })
  }

  private attach(ticket: LanguageServerTicket, url: string) {
    this.ticket = ticket
    const socket = (this.socket = new WebSocket(url))
    socket.addEventListener("open", () => {
      if (this.gone || this.socket !== socket) return
      this.stopSteady = after("10 seconds", () => (this.retries = 0))
      this.stopPing = every("20 seconds", () => socket.readyState === WebSocket.OPEN && socket.send(LSP_PING))
      this.client = new Client({
        state: { value: { state: "open" }, onChange: () => ({ dispose: () => {} }) },
        setListener: (listener) => {
          this.listener = listener
        },
        send: (message) => {
          const out = this.outgoing(fieldsOf(message))
          if (out !== null && socket.readyState === WebSocket.OPEN) socket.send(toJson(out))
          return Promise.resolve()
        },
        toString: () => `language server ${this.ticket?.name ?? ""}`,
      })
      this.say({ state: "ready", name: ticket.name })
    })
    socket.addEventListener("message", (e: MessageEvent<unknown>) => {
      if (typeof e.data === "string" && this.socket === socket) this.received(fieldsOf(parseJson(e.data)))
    })
    socket.addEventListener("close", (e) => {
      if (this.gone || this.socket !== socket) return
      this.socket = null
      this.drop()
      this.retry(e.reason || "The language server's connection closed")
    })
  }

  private hear(message: Message) {
    if (isWire(message)) this.listener?.(message)
  }

  private serves(uri: string) {
    const ticket = this.ticket
    if (ticket === null || refOf(ticket, uri) === null) return false
    const language = languageOf(Uri.parse(uri).path)
    return language !== null && ticket.languages.includes(language)
  }

  private outgoing(message: Message): Message | null {
    const method = stringOf(message["method"])
    if (method === null) return message
    const params = fieldsOf(message["params"])
    const document = fieldsOf(params["textDocument"])
    const named = stringOf(document["uri"])
    const withDocument = (uri: string, more: Readonly<Record<string, unknown>> = {}): Message => ({
      ...message,
      params: { ...params, textDocument: { ...document, uri, ...more } },
    })
    if (method === "textDocument/didOpen" && named !== null) {
      const uri = editor
        .getModels()
        .find((m) => m.uri.toString(true).toLowerCase() === named)
        ?.uri.toString()
      if (uri === undefined || !this.serves(uri)) return null
      this.opened.set(named, uri)
      return withDocument(uri, { languageId: languageOf(Uri.parse(uri).path) ?? document["languageId"] })
    }
    if ((method === "textDocument/didChange" || method === "textDocument/didClose") && named !== null) {
      const uri = this.opened.get(named)
      if (uri === undefined) return null
      if (method === "textDocument/didClose") this.opened.delete(named)
      const text = method === "textDocument/didChange" && this.whole ? editor.getModel(Uri.parse(uri))?.getValue() : undefined
      const changed = withDocument(uri)
      return text === undefined ? changed : { ...changed, params: { ...fieldsOf(changed["params"]), contentChanges: [{ text }] } }
    }
    const id = message["id"]
    if (named !== null) {
      const uri = this.opened.get(plain(named).toLowerCase())
      if (uri === undefined) {
        if (id !== undefined) void Promise.resolve().then(() => this.hear({ jsonrpc: "2.0", id, result: null }))
        return null
      }
      if (id !== undefined) this.asked.set(id, method)
      return withDocument(uri)
    }
    if (id !== undefined) this.asked.set(id, method)
    return message
  }

  private received(message: Message) {
    const method = stringOf(message["method"])
    if (method === "textDocument/publishDiagnostics") {
      const params = fieldsOf(message["params"])
      const uri = stringOf(params["uri"])
      return this.hear(uri === null ? message : { ...message, params: { ...params, uri: plain(uri) } })
    }
    if (method !== null) return this.hear(message)
    const about = this.asked.get(message["id"])
    this.asked.delete(message["id"])
    if (about === "initialize") {
      const sync: unknown = fieldsOf(fieldsOf(message["result"])["capabilities"])["textDocumentSync"]
      this.whole = (typeof sync === "number" ? sync : fieldsOf(sync)["change"]) === 1
    }
    if (about === undefined || !PLACES.has(about)) return this.hear(message)
    const places = listOf(Array.isArray(message["result"]) ? message["result"] : [message["result"]]).flatMap((given) => {
      const place = fieldsOf(given)
      const key = stringOf(place["uri"]) === null ? "targetUri" : "uri"
      const address = stringOf(place[key])
      if (address === null) return []
      const uri = plain(address)
      return [{ place: { ...place, [key]: uri }, uri }]
    })
    void this.load(places.map((p) => p.uri)).then((loaded) => this.hear({ ...message, result: places.filter((p) => loaded.has(p.uri)).map((p) => p.place) }))
    return undefined
  }

  private load(uris: ReadonlyArray<string>): Promise<ReadonlySet<string>> {
    const ticket = this.ticket
    return Promise.all(
      [...new Set(uris)].map((uri): Promise<string | null> => {
        if (editor.getModel(Uri.parse(uri)) !== null) return Promise.resolve(uri)
        const file = ticket === null ? null : refOf(ticket, uri)
        if (file === null) return Promise.resolve(null)
        return runExit(callRpc(this.at.host, "learning.file", { id: this.at.subject, file })).then((exit) => {
          if (!Exit.isSuccess(exit)) return null
          modelFor({ ...exit.value, uri })
          return uri
        })
      }),
    ).then((found) => new Set(found.filter((u) => u !== null)))
  }

  private drop() {
    this.stopPing?.()
    this.stopSteady?.()
    this.stopPing = this.stopSteady = undefined
    const waitingIds = [...this.asked.keys()]
    this.asked.clear()
    for (const id of waitingIds) this.hear({ jsonrpc: "2.0", id, result: null })
    this.client?.dispose()
    this.client = null
    this.listener = undefined
    this.opened.clear()
  }

  private retry(reason: string) {
    if (this.gone) return
    if (this.retries >= 4 || this.users === 0) {
      this.say({ state: "closed", reason })
      if (this.users === 0) this.end()
      return
    }
    this.retries++
    this.say({ state: "connecting" })
    this.stopRetry = after(Math.min(500 * 2 ** this.retries, 8000), () => this.connect())
  }

  again() {
    if (this.gone || this.status.state !== "closed") return
    this.retries = 0
    this.connect()
  }
}

const sessions = new Map<string, Session>()
let entered: string | null = null

function enter(at: Workspace) {
  const key = `${at.host}\n${at.subject}`
  if (entered === key) return
  entered = key
  for (const session of sessions.values()) session.end()
  for (const model of editor.getModels()) model.dispose()
}

function serverOf(at: Workspace, language: string | null) {
  const server = language === null ? null : languageServerFor(language)
  if (server === null || language === null) return null
  const key = `${at.host}\n${at.subject}\n${server.id}`
  const session = sessions.get(key) ?? new Session(at, language, () => sessions.delete(key))
  sessions.set(key, session)
  return { session, release: session.use() }
}

const FONT = '"JetBrains Mono Variable", "Symbols Nerd Font Mono", monospace'
const noServer = (): (() => void) => () => {}
const noStatus = (): LspStatus | null => null

function ServerStatus({ server }: { server: Session | null }) {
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

interface Made {
  readonly instance: editor.IStandaloneCodeEditor
  readonly own: editor.ITextModel
}

export default function MonacoEditor({ spec, file, block }: { spec: EditorSpec; file: GuideFile; block: number | null }) {
  const { at, canAsk, setDraft } = useGuide()
  const box = useRef<HTMLDivElement>(null)
  const view = useRef<Made | null>(null)
  const [made, setMade] = useState<Made | null>(null)
  const [server, setServer] = useState<Session | null>(null)
  const [edited, setEdited] = useState(file.edited)
  const [elsewhere, setElsewhere] = useState<string | null>(null)
  const [tall, setTall] = useState(false)
  const [lines, setLines] = useState(() => file.content.split("\n").length)
  const [error, setError] = useState<string | null>(null)
  const typing = !spec.readonly && canAsk
  const { host, subject } = at
  const { uri, language } = file
  const { root, path } = spec.file
  const first = spec.lines?.start ?? null
  const last = spec.lines?.end ?? null
  const read = useRef({ content: file.content, taken: false })
  const types = useRef(typing)
  useEffect(() => {
    types.current = typing
  }, [typing])

  useEffect(() => {
    const el = box.current
    if (el === null) return undefined
    enter({ host, subject })
    applyTheme()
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
      fixedOverflowWidgets: true,
      scrollbar: { alwaysConsumeMouseWheel: false, verticalScrollbarSize: 10, horizontalScrollbarSize: 10 },
      padding: { top: PADDING, bottom: PADDING },
    })
    view.current = { instance, own }
    setMade({ instance, own })
    setLines(own.getLineCount())
    const used = serverOf({ host, subject }, language)
    setServer(used?.session ?? null)
    const opener = (target: Uri, where: IRange | IPosition | undefined) => {
      const model = editor.getModel(target)
      if (model === null) return false
      instance.setModel(model)
      instance.updateOptions({ readOnly: true })
      const line = lineOf(where)
      if (line !== null) {
        instance.setPosition({ lineNumber: line, column: 1 })
        instance.revealLineInCenter(line)
      }
      const folder = own.uri.path.endsWith(path) ? own.uri.path.slice(0, own.uri.path.length - path.length) : null
      setElsewhere(folder !== null && target.path.startsWith(folder) ? target.path.slice(folder.length) : target.path)
      return true
    }
    openers.set(instance, opener)
    const pending: { cancel: (() => void) | null } = { cancel: null }
    const save = () => {
      pending.cancel = null
      const version = own.getVersionId()
      void runExit(callRpc(host, "learning.saveFile", { id: subject, file: { root, path }, content: own.getValue() })).then((exit) => {
        if (Exit.isSuccess(exit)) {
          if (own.isDisposed() || own.getVersionId() === version) waiting.delete(own.uri.toString())
          setEdited(exit.value.edited)
          setError(null)
        } else setError(exitError(exit) ?? "Your copy wasn't kept")
      })
    }
    const typed = own.onDidChangeContent(() => {
      setLines(own.getLineCount())
      if (!types.current || now.reading) return
      waiting.add(own.uri.toString())
      pending.cancel?.()
      pending.cancel = after("700 millis", save)
    })
    if (waits && types.current) save()
    return () => {
      if (pending.cancel !== null) {
        pending.cancel()
        save()
      }
      typed.dispose()
      if (openers.get(instance) === opener) openers.delete(instance)
      used?.release()
      instance.dispose()
      view.current = null
      setMade(null)
    }
  }, [host, subject, uri, language, root, path])

  useEffect(() => {
    made?.instance.updateOptions({ readOnly: !typing || elsewhere !== null })
  }, [made, typing, elsewhere])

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
    if (view.current === null) return
    view.current.instance.setModel(view.current.own)
    setElsewhere(null)
  }
  const reset = () => {
    void runExit(callRpc(host, "learning.resetFile", { id: subject, file: { root, path } })).then((exit) => {
      if (!Exit.isSuccess(exit)) return setError(exitError(exit) ?? "Your copy wasn't dropped")
      if (view.current !== null) {
        put(view.current.own, exit.value.content)
        waiting.delete(view.current.own.uri.toString())
      }
      setEdited(false)
      return setError(null)
    })
  }
  const ask = (text?: string) => {
    const cur = view.current
    const selection = cur?.instance.getSelection() ?? null
    const picked = cur !== null && selection !== null && !selection.isEmpty()
    const quote = picked ? cur.own.getValueInRange(selection).slice(0, GUIDE_QUOTE_MAX) : ""
    const end = picked
      ? selection.endColumn === 1 && selection.endLineNumber > selection.startLineNumber
        ? selection.endLineNumber - 1
        : selection.endLineNumber
      : last
    setDraft({ block, quote, file: { root, path }, start: (picked ? selection.startLineNumber : first) ?? undefined, end: end ?? undefined, text })
  }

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
      <div
        ref={box}
        className={clsx("w-full", !typing && "guide-readonly")}
        style={{ height: rowsOf(spec, lines, tall) * LINE + PADDING * 2 }}
        data-testid="guide-editor"
      />
      {error !== null && <div className="border-t border-line px-3 py-1.5 text-[12px] text-red-400">{error}</div>}
    </EditorFrame>
  )
}
