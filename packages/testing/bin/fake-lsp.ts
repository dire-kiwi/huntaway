// Stand-in LSP server over stdio for guide editor tests.
import { isObject, list, str } from "./lib.ts"
import type { Json } from "./lib.ts"

const documents = new Map<string, string>()
let root: string | null = null
const DEP = "node_modules/.pnpm/dep%401.0.0/node_modules/dep/index.d.ts"

const send = (message: Json): void => {
  const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }))
  process.stdout.write(Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]))
}

const diagnose = (uri: string): void => {
  const diagnostics = (documents.get(uri) ?? "").split("\n").flatMap((line, i) => {
    const at = line.indexOf("fake-error")
    return at < 0
      ? []
      : [
          {
            range: { start: { line: i, character: at }, end: { line: i, character: at + 10 } },
            severity: 1,
            source: "fake-lsp",
            message: "fake-lsp: an error here",
          },
        ]
  })
  send({ method: "textDocument/publishDiagnostics", params: { uri, diagnostics } })
}

const wordAt = (uri: string, position: Json): string | null => {
  const line = (documents.get(uri) ?? "").split("\n")[Number(position["line"])] ?? ""
  const at = Number(position["character"])
  const word = (/[A-Za-z0-9_]*$/.exec(line.slice(0, at))?.[0] ?? "") + (/^[A-Za-z0-9_]*/.exec(line.slice(at))?.[0] ?? "")
  return word || null
}

const handle = (message: Json): void => {
  const [method, id] = [message["method"], message["id"]]
  const params = isObject(message["params"]) ? message["params"] : {}
  const doc = isObject(params["textDocument"]) ? params["textDocument"] : {}
  const uri = str(doc["uri"])
  const pos = isObject(params["position"]) ? params["position"] : {}
  switch (method) {
    case "initialize":
      root = typeof params["rootUri"] === "string" ? params["rootUri"] : null
      return send({
        id,
        result: {
          capabilities: { textDocumentSync: 1, hoverProvider: true, definitionProvider: true, completionProvider: { triggerCharacters: ["."] } },
          serverInfo: { name: "fake-lsp", root: params["rootUri"] ?? null },
        },
      })
    case "textDocument/didOpen":
      documents.set(uri, str(doc["text"]))
      return diagnose(uri)
    case "textDocument/didChange": {
      const last = list(params["contentChanges"]).at(-1)
      if (isObject(last) && typeof last["text"] === "string") documents.set(uri, last["text"])
      return diagnose(uri)
    }
    case "textDocument/didClose":
      return void documents.delete(uri)
    case "textDocument/hover": {
      const word = wordAt(uri, pos)
      return send({ id, result: word === null ? null : { contents: { kind: "markdown", value: `fake-lsp hover: \`${word}\`` } } })
    }
    case "textDocument/definition": {
      const range = { start: { line: 0, character: 0 }, end: { line: 0, character: 0 } }
      return send({ id, result: [{ uri: root !== null && wordAt(uri, pos) === "fakeDep" ? `${root}/${DEP}` : uri, range }] })
    }
    case "textDocument/completion":
      return send({ id, result: { isIncomplete: false, items: [{ label: "fakeCompletion", kind: 3, detail: "fake-lsp" }] } })
    case "shutdown":
      return send({ id, result: null })
    case "exit":
      return process.exit(0)
    default:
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
