import { assert, describe, it } from "@effect/vitest"
import { Option, Schema } from "effect"
import { frame, UNFRAMED, unframe } from "./framing.ts"
import { rooted } from "./initialize.ts"
import { majorOf, serverFor } from "./servers.ts"

const parsed = (json: string): unknown => Option.getOrUndefined(Schema.decodeOption(Schema.fromJsonString(Schema.Unknown))(json))
const text = (b: Uint8Array) => new TextDecoder().decode(b)
const bytes = (s: string) => new TextEncoder().encode(s)

describe("LSP framing, servers, and initialize", () => {
  it("frames/unframes across arbitrary chunks and rejects non-protocol streams", () => {
    assert.strictEqual(text(frame('{"a":"é"}')), 'Content-Length: 10\r\n\r\n{"a":"é"}')
    const all = bytes(text(frame('{"id":1}')) + text(frame('{"m":"é"}')) + "Content-Length: 4\r\nContent-Type: x\r\n\r\ntrue")
    for (const size of [1, 3, 7, 1000]) {
      let state = UNFRAMED
      const got: Array<string> = []
      for (let i = 0; i < all.length; i += size) {
        const [next, msgs] = unframe(state, all.slice(i, i + size))
        state = next
        got.push(...msgs)
      }
      assert.deepStrictEqual([got, state.rest.length], [['{"id":1}', '{"m":"é"}', "true"], 0], `in chunks of ${size}`)
    }
    const [st, msgs] = unframe(UNFRAMED, bytes("Hello: there\r\n\r\n{}"))
    assert.deepStrictEqual([st.broken, msgs, unframe(st, frame("{}"))[1]], [true, [], []])
    assert.deepStrictEqual(
      [unframe(UNFRAMED, bytes("x".repeat(9000)))[0].broken, unframe(UNFRAMED, bytes("Content-Length: 99999999999\r\n\r\n"))[0].broken],
      [true, true],
    )
  })

  it("maps languages to servers, reads major versions, and rewrites initialize requests", () => {
    assert.deepStrictEqual(
      [serverFor("typescriptreact")?.id, serverFor("rust")?.name, serverFor("cpp")?.id, serverFor("markdown")],
      ["typescript", "rust-analyzer", "clangd", null],
    )
    assert.deepStrictEqual(serverFor("rust")?.options?.({ repo: "/r", work: "/w" }), { cargo: { targetDir: "/w/.lsp/rust-target" } })
    assert.deepStrictEqual([majorOf('{ "name": "typescript", "version": "7.0.2" }'), majorOf('{"version":"5.9.3"}'), majorOf("{}")], [7, 5, null])
    const roots = { repo: "/r", repoUri: "file:///r", workUri: "file:///w", options: { cargo: { targetDir: "/w/t" } } }
    const folders = [
      { uri: "file:///r", name: "repository" },
      { uri: "file:///w", name: "folder" },
    ]
    const init = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{"x":1}}}'
    const base = { rootUri: "file:///r", rootPath: "/r", workspaceFolders: folders }
    assert.deepStrictEqual(parsed(rooted(init, roots)), {
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { processId: null, capabilities: { x: 1 }, ...base, initializationOptions: { cargo: { targetDir: "/w/t" } } },
    })
    assert.deepInclude(parsed(rooted('{"id":1,"method":"initialize","params":{"initializationOptions":{"a":1}}}', { ...roots, options: null })), {
      params: { initializationOptions: { a: 1 }, ...base },
    })
    for (const other of [
      '{"jsonrpc":"2.0","method":"initialized","params":{}}',
      '{"id":2,"method":"textDocument/hover","params":{"text":"initialize"}}',
      "not json initialize",
    ]) {
      assert.strictEqual(rooted(other, roots), other)
    }
  })
})
