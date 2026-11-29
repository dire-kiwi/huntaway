// HE-137: a guide's editors' language servers (docs/plan/16-learning.md, "Language servers"). The host runs one for a
// socket (`learning.languageServer` gives its ticket, `/api/lsp/<ticket>` is the socket, a message of the protocol to
// a text frame); Monaco's own client speaks the protocol over it, and gives the editors its hovers, definitions,
// completions and diagnostics. One connection to a server for a subject, kept while an editor uses it and for a short
// while after, opened again when it drops.
//
// Between Monaco's client and the socket, a session:
// - gives the server only the documents that are its own: of its languages, in the subject's repository or folder
//   (the client opens every model in every server), and answers the client's requests about any other with nothing;
// - names a document as the host does. The client lower-cases a document's address when it opens it and not when it
//   asks about it, which names two files where the file system tells case apart;
// - loads the files a definition or a reference leads to before the client is told of them, so the editor can show
//   them, and names each as the client does (a server may escape a path's `@` or space, which the client doesn't);
// - sends a server that takes whole documents the whole document on a change (the client sends only what changed).
import { callRpc, hostSocketUrl } from "@huntaway/client"
import { HostId, languageOf, languageServerFor, LSP_PING, type GuideFileRef, type LanguageServerTicket } from "@huntaway/contracts"
import { Effect, Exit } from "effect"
import { MonacoLspClient } from "monaco-lsp-client"
import { errorText, isTagged, runExit } from "../../../state/mutation"
import { after, every } from "../../../state/timers"
import { fieldsOf, listOf, stringOf as textOf } from "../../task/thread/fields"
import { parseJson, toJson } from "../../ui"
import type { Workspace } from "./context"
import { editor, modelFor, Uri } from "./monaco"

/** How a file's language server stands. `none`: the host has none for the language (`reason` says what to install). */
export type LspStatus =
  | { readonly state: "connecting" }
  | { readonly state: "ready"; readonly name: string }
  | { readonly state: "none"; readonly reason: string }
  | { readonly state: "closed"; readonly reason: string }

type Message = Readonly<Record<string, unknown>>

/** What Monaco's client speaks over, as its own types have it (they aren't exported by name): a transport, its listener and the protocol's messages. */
type Transport = ConstructorParameters<typeof MonacoLspClient>[0]
type Listener = NonNullable<Parameters<Transport["setListener"]>[0]>
type Wire = Parameters<Listener>[0]

/** A message read off the socket (or made here) as the client takes one: any JSON-RPC message. */
const isWire = (message: object): message is Wire => "jsonrpc" in message

/** How long a connection no editor uses is kept, for a page of the guide opened next. */
const IDLE = "45 seconds"
const PING_EVERY = "20 seconds"
/** How many times in a row a connection that drops is opened again. */
const RETRIES = 4

/** The requests whose answers are places in files, which the editor can show only once it has them. */
const PLACES: ReadonlySet<string> = new Set([
  "textDocument/definition",
  "textDocument/typeDefinition",
  "textDocument/implementation",
  "textDocument/declaration",
  "textDocument/references",
])

/** `x` if it's a string, else null. */
const stringOf = (x: unknown): string | null => textOf(x) ?? null

/** An address as Monaco says it when asked not to escape it, which is how its client keys the documents it opens. */
const plain = (uri: string): string => Uri.parse(uri).toString(true)

/** Monaco's client, which keeps what it registered so that it can be let go of with its connection. */
class Client extends MonacoLspClient {
  // Set by `createFeatures`, which the constructor above calls: no initialiser, which would run after it and undo it.
  declare private features: { dispose(): void } | undefined

  protected override createFeatures() {
    const made = super.createFeatures()
    this.features = made
    return made
  }

  /** Takes its providers out of the editors, and stops following their models. */
  dispose(): void {
    this.features?.dispose()
    // The client has no way to stop of its own: what follows the models is its `_bridge`, each model's its own entry.
    const bridge = fieldsOf(Reflect.get(this, "_bridge"))
    const models: unknown = bridge["_managedModels"]
    if (models instanceof Map) for (const managed of models.values()) disposeOf(managed)
    disposeOf(bridge)
  }
}

const disposeOf = (value: unknown): void => {
  const dispose: unknown = fieldsOf(value)["dispose"]
  if (typeof dispose === "function") Reflect.apply(dispose, value, [])
}

/** A connection to one language server for a subject. */
class Session {
  status: LspStatus = { state: "connecting" }
  private readonly watchers = new Set<() => void>()
  private users = 0
  private ticket: LanguageServerTicket | null = null
  private socket: WebSocket | null = null
  private client: Client | null = null
  private listener: Listener | undefined
  /** The documents the server has open: the address the client opened each by, and the one the host knows it by. */
  private readonly opened = new Map<string, string>()
  /** The requests sent and not yet answered, by id, with their methods. */
  private readonly asked = new Map<unknown, string>()
  /** The server takes a changed document whole, not the ranges that changed. */
  private whole = false
  private retries = 0
  private gone = false
  private stopPing: (() => void) | undefined
  private stopIdle: (() => void) | undefined
  private stopRetry: (() => void) | undefined
  private stopSteady: (() => void) | undefined

  private readonly at: Workspace
  private readonly language: string
  /** Takes it out of the sessions there are, once it has ended. */
  private readonly forget: () => void

  constructor(at: Workspace, language: string, forget: () => void) {
    this.at = at
    this.language = language
    this.forget = forget
    this.connect()
  }

  readonly subscribe = (watcher: () => void): (() => void) => {
    this.watchers.add(watcher)
    return () => this.watchers.delete(watcher)
  }

  readonly current = (): LspStatus => this.status

  /** An editor uses it from now until the returned function is called. */
  use(): () => void {
    this.users++
    this.stopIdle?.()
    this.stopIdle = undefined
    let released = false
    return () => {
      if (released) return
      released = true
      this.users--
      if (this.users === 0) this.stopIdle = after(IDLE, () => this.end())
    }
  }

  /** Stops it for good: its socket closed (the host stops the server), its providers taken out. */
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

  private say(status: LspStatus): void {
    this.status = status
    for (const watcher of this.watchers) watcher()
  }

  private connect(): void {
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
      // The host has no server for the language: nothing to try again.
      if (isTagged(error, "Unavailable") && fieldsOf(error)["what"] === "language server") {
        return this.say({ state: "none", reason: stringOf(fieldsOf(error)["reason"]) ?? "This host has no language server for it" })
      }
      return this.retry(errorText(error))
    })
  }

  private attach(ticket: LanguageServerTicket, url: string): void {
    this.ticket = ticket
    const socket = new WebSocket(url)
    this.socket = socket
    socket.addEventListener("open", () => {
      if (this.gone || this.socket !== socket) return
      // Open for a while: a drop after that starts its retries over.
      this.stopSteady = after("10 seconds", () => (this.retries = 0))
      this.stopPing = every(PING_EVERY, () => socket.readyState === WebSocket.OPEN && socket.send(LSP_PING))
      this.client = new Client(this.transport(socket))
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

  /** What Monaco's client is given to send and hear the protocol's messages over. */
  private transport(socket: WebSocket): Transport {
    const transport: Transport = {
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
    }
    return transport
  }

  /** Gives the client a message, as one of the protocol's. */
  private hear(message: Message): void {
    if (isWire(message)) this.listener?.(message)
  }

  /** The files of this server's: of its languages, in the subject's repository or its folder. */
  private serves(uri: string): boolean {
    const ticket = this.ticket
    if (ticket === null || refOf(ticket, uri) === null) return false
    const language = languageOf(Uri.parse(uri).path)
    return language !== null && ticket.languages.includes(language)
  }

  /** A message of the client's as the server is sent it; null for one that isn't sent. */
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
      // Opened by its lower-cased address: the model it is of says its real one.
      const model = editor.getModels().find((m) => m.uri.toString(true).toLowerCase() === named)
      const uri = model?.uri.toString()
      if (uri === undefined || !this.serves(uri)) return null
      this.opened.set(named, uri)
      return withDocument(uri, { languageId: languageOf(Uri.parse(uri).path) ?? document["languageId"] })
    }
    if ((method === "textDocument/didChange" || method === "textDocument/didClose") && named !== null) {
      const uri = this.opened.get(named)
      if (uri === undefined) return null
      if (method === "textDocument/didClose") this.opened.delete(named)
      // The client sends each change as the range it replaced, whatever the server asked for: one that takes whole
      // documents is sent the document as it is now.
      const text = method === "textDocument/didChange" && this.whole ? editor.getModel(Uri.parse(uri))?.getValue() : undefined
      const changed = withDocument(uri)
      return text === undefined ? changed : { ...changed, params: { ...fieldsOf(changed["params"]), contentChanges: [{ text }] } }
    }
    const id = message["id"]
    if (named !== null) {
      const uri = this.opened.get(plain(named).toLowerCase())
      // About a document that isn't this server's: answered with nothing, here.
      if (uri === undefined) {
        if (id !== undefined) this.deliver({ jsonrpc: "2.0", id, result: null })
        return null
      }
      if (id !== undefined) this.asked.set(id, method)
      return withDocument(uri)
    }
    if (id !== undefined) this.asked.set(id, method)
    return message
  }

  private deliver(message: Message): void {
    // After the caller's own send has returned, as an answer over a socket would come.
    void Promise.resolve().then(() => this.hear(message))
  }

  /** A message of the server's, given to the client: its diagnostics by the address the client knows, its places once their files are loaded. */
  private received(message: Message): void {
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
      // How the server takes a document's changes: whole (1), or as ranges.
      const sync: unknown = fieldsOf(fieldsOf(message["result"])["capabilities"])["textDocumentSync"]
      this.whole = (typeof sync === "number" ? sync : fieldsOf(sync)["change"]) === 1
    }
    if (about === undefined || !PLACES.has(about)) return this.hear(message)
    // Each place by the address the client knows a file by, as its diagnostics are: a server escapes what it likes of a
    // path (`@` in `node_modules/.pnpm/<name>@<version>`, a space), and the client looks a place's file up by the
    // address as it's sent, among models it keyed unescaped.
    const places = listOf(Array.isArray(message["result"]) ? message["result"] : [message["result"]]).flatMap((given) => {
      const place = fieldsOf(given)
      const key = stringOf(place["uri"]) === null ? "targetUri" : "uri"
      const address = stringOf(place[key])
      if (address === null) return []
      const uri = plain(address)
      return [{ place: { ...place, [key]: uri }, uri }]
    })
    void this.load(places.map((p) => p.uri)).then((loaded) => {
      // Only the places whose files the editor has: one outside the repository and the folder can't be shown.
      const shown = places.filter((p) => loaded.has(p.uri)).map((p) => p.place)
      this.hear({ ...message, result: shown })
    })
    return undefined
  }

  /** Loads the files at `uris` that have no model yet; those that have one after. */
  private load(uris: ReadonlyArray<string>): Promise<ReadonlySet<string>> {
    const ticket = this.ticket
    const each = [...new Set(uris)].map((uri): Promise<string | null> => {
      if (editor.getModel(Uri.parse(uri)) !== null) return Promise.resolve(uri)
      const file = ticket === null ? null : refOf(ticket, uri)
      if (file === null) return Promise.resolve(null)
      return runExit(callRpc(this.at.host, "learning.file", { id: this.at.subject, file })).then((exit) => {
        if (!Exit.isSuccess(exit)) return null
        modelFor({ ...exit.value, uri })
        return uri
      })
    })
    return Promise.all(each).then((found) => new Set(found.filter((u) => u !== null)))
  }

  /** The connection is gone: the client let go of, and what it still waits for answered with nothing. */
  private drop(): void {
    this.stopPing?.()
    this.stopSteady?.()
    this.stopPing = undefined
    this.stopSteady = undefined
    const waiting = [...this.asked.keys()]
    this.asked.clear()
    for (const id of waiting) this.hear({ jsonrpc: "2.0", id, result: null })
    this.client?.dispose()
    this.client = null
    this.listener = undefined
    this.opened.clear()
  }

  private retry(reason: string): void {
    if (this.gone) return
    if (this.retries >= RETRIES || this.users === 0) {
      this.say({ state: "closed", reason })
      // Opened again by the next editor that asks for it.
      if (this.users === 0) this.end()
      return
    }
    this.retries++
    this.say({ state: "connecting" })
    this.stopRetry = after(Math.min(500 * 2 ** this.retries, 8000), () => this.connect())
  }

  /** Tries again, after it gave up. */
  again(): void {
    if (this.gone || this.status.state !== "closed") return
    this.retries = 0
    this.connect()
  }
}

/** The file an address is, if it's in the server's repository or folder. */
export function refOf(ticket: Pick<LanguageServerTicket, "repo_uri" | "work_uri">, uri: string): GuideFileRef | null {
  const at = plain(uri)
  for (const root of ["work", "repo"] as const) {
    const prefix = `${plain(root === "repo" ? ticket.repo_uri : ticket.work_uri)}/`
    if (at.startsWith(prefix)) return { root, path: at.slice(prefix.length) }
  }
  return null
}

const sessions = new Map<string, Session>()
let entered: string | null = null

/**
 * The guide of `at` is the one on screen from now. A model is a file by its address on its host, and what a user typed
 * in it is one subject's: when the subject changes, the models and the connections of the one before go.
 */
export function enter(at: Workspace): void {
  const key = `${at.host}\n${at.subject}`
  if (entered === key) return
  entered = key
  for (const session of sessions.values()) session.end()
  for (const model of editor.getModels()) model.dispose()
}

/** A language server for `language` in `at`, used until the returned `release` is called; null when the board knows none for it. */
export function serverOf(
  at: Workspace,
  language: string | null,
): { readonly session: Pick<Session, "subscribe" | "current" | "again">; readonly release: () => void } | null {
  const server = language === null ? null : languageServerFor(language)
  if (server === null || language === null) return null
  const key = `${at.host}\n${at.subject}\n${server.id}`
  const session = sessions.get(key) ?? new Session(at, language, () => sessions.delete(key))
  sessions.set(key, session)
  return { session, release: session.use() }
}
