// A stand-in language server (HE-137), for the guide's editors: it speaks the Language Server Protocol over stdio as far
// as the board's editors use it. Put where the board looks for one (a repository's
// `node_modules/.bin/typescript-language-server`, say) by a test.
//
// - `initialize`: it serves hovers, definitions and completions, and takes whole documents. Its answer's `serverInfo`
//   says the root it was given (`root`).
// - A document opened or changed: `textDocument/publishDiagnostics` with an error on each line containing `fake-error`
//   ("fake-lsp: an error here"), none otherwise.
// - `textDocument/hover`: "fake-lsp hover: <the word under the position>" (nothing off a word).
// - `textDocument/definition`: the first line of the same document; for the word `fakeDep`, the first line of
//   `node_modules/.pnpm/dep@1.0.0/node_modules/dep/index.d.ts` under the root, its `@` escaped (`%40`) in the address,
//   as TypeScript's server escapes it.
// - `textDocument/completion`: `fakeCompletion`.
// - `shutdown`, then `exit`, end it; so does its stdin closing.

type Json = Record<string, unknown>
const isObject = (v: unknown): v is Json => typeof v === "object" && v !== null && !Array.isArray(v)

const documents = new Map<string, string>()

/** The root it was started in, as `initialize` gave it. */
let root: string | null = null

/** The dependency `fakeDep` is defined in, from the root, as its address has it. */
const DEP = "node_modules/.pnpm/dep%401.0.0/node_modules/dep/index.d.ts"

const send = (message: Json): void => {
  const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }))
  process.stdout.write(Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]))
}

const diagnose = (uri: string): void => {
  const lines = (documents.get(uri) ?? "").split("\n")
  const diagnostics = lines.flatMap((line, i) => {
    const at = line.indexOf("fake-error")
    if (at < 0) return []
    const range = { start: { line: i, character: at }, end: { line: i, character: at + "fake-error".length } }
    return [{ range, severity: 1, source: "fake-lsp", message: "fake-lsp: an error here" }]
  })
  send({ method: "textDocument/publishDiagnostics", params: { uri, diagnostics } })
}

const wordAt = (uri: string, position: Json): string | null => {
  const line = (documents.get(uri) ?? "").split("\n")[Number(position["line"])] ?? ""
  const at = Number(position["character"])
  const before = /[A-Za-z0-9_]*$/.exec(line.slice(0, at))?.[0] ?? ""
  const after = /^[A-Za-z0-9_]*/.exec(line.slice(at))?.[0] ?? ""
  return before + after === "" ? null : before + after
}

const handle = (message: Json): void => {
  const method = message["method"]
  const id = message["id"]
  const params = isObject(message["params"]) ? message["params"] : {}
  const document = isObject(params["textDocument"]) ? params["textDocument"] : {}
  const uri = typeof document["uri"] === "string" ? document["uri"] : ""
  const position = isObject(params["position"]) ? params["position"] : {}
  switch (method) {
    case "initialize":
      root = typeof params["rootUri"] === "string" ? params["rootUri"] : null
      send({
        id,
        result: {
          capabilities: { textDocumentSync: 1, hoverProvider: true, definitionProvider: true, completionProvider: { triggerCharacters: ["."] } },
          serverInfo: { name: "fake-lsp", root: params["rootUri"] ?? null },
        },
      })
      return
    case "textDocument/didOpen":
      documents.set(uri, typeof document["text"] === "string" ? document["text"] : "")
      diagnose(uri)
      return
    case "textDocument/didChange": {
      const changes = Array.isArray(params["contentChanges"]) ? params["contentChanges"] : []
      const last: unknown = changes.at(-1)
      if (isObject(last) && typeof last["text"] === "string") documents.set(uri, last["text"])
      diagnose(uri)
      return
    }
    case "textDocument/didClose":
      documents.delete(uri)
      return
    case "textDocument/hover": {
      const word = wordAt(uri, position)
      send({ id, result: word === null ? null : { contents: { kind: "markdown", value: `fake-lsp hover: \`${word}\`` } } })
      return
    }
    case "textDocument/definition": {
      const start = { start: { line: 0, character: 0 }, end: { line: 0, character: 0 } }
      const elsewhere = root !== null && wordAt(uri, position) === "fakeDep"
      send({ id, result: [{ uri: elsewhere ? `${root}/${DEP}` : uri, range: start }] })
      return
    }
    case "textDocument/completion":
      send({ id, result: { isIncomplete: false, items: [{ label: "fakeCompletion", kind: 3, detail: "fake-lsp" }] } })
      return
    case "shutdown":
      send({ id, result: null })
      return
    case "exit":
      return process.exit(0)
    default:
      // A request it doesn't serve is answered so; a notification is dropped.
      if (id !== undefined && typeof method === "string") send({ id, error: { code: -32601, message: `fake-lsp doesn't serve ${method}` } })
  }
}

let buffer = Buffer.alloc(0)
process.stdin.on("data", (chunk: Buffer) => {
  buffer = Buffer.concat([buffer, chunk])
  for (;;) {
    const end = buffer.indexOf("\r\n\r\n")
    if (end < 0) return
    const length = Number(/content-length:\s*(\d+)/i.exec(buffer.subarray(0, end).toString())?.[1] ?? Number.NaN)
    if (!Number.isFinite(length)) process.exit(2)
    if (buffer.length < end + 4 + length) return
    const text = buffer.subarray(end + 4, end + 4 + length).toString()
    buffer = buffer.subarray(end + 4 + length)
    try {
      const message: unknown = JSON.parse(text)
      if (isObject(message)) handle(message)
    } catch {
      process.exit(2)
    }
  }
})
process.stdin.on("end", () => process.exit(0))
