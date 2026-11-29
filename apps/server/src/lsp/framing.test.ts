import { assert, describe, it } from "@effect/vitest"
import { frame, UNFRAMED, unframe } from "./framing.ts"
import { majorOf, serverFor } from "./servers.ts"

// The Language Server Protocol's framing over a server's stdio, and the servers the board knows (HE-137).

const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes)
const bytes = (s: string) => new TextEncoder().encode(s)

describe("a language server's framing", () => {
  it("gives a message its length in bytes", () => {
    assert.strictEqual(text(frame('{"a":"é"}')), 'Content-Length: 10\r\n\r\n{"a":"é"}')
  })

  it("cuts a server's output into its messages, however it's chunked", () => {
    const stream = text(frame('{"id":1}')) + text(frame('{"m":"é"}')) + "Content-Length: 4\r\nContent-Type: x\r\n\r\ntrue"
    for (const size of [1, 3, 7, 1000]) {
      let state = UNFRAMED
      const got: Array<string> = []
      const all = bytes(stream)
      for (let i = 0; i < all.length; i += size) {
        const [next, messages] = unframe(state, all.slice(i, i + size))
        state = next
        got.push(...messages)
      }
      assert.deepStrictEqual(got, ['{"id":1}', '{"m":"é"}', "true"], `in chunks of ${size}`)
      assert.strictEqual(state.rest.length, 0)
    }
  })

  it("gives up on a stream that isn't the protocol's", () => {
    const [state, messages] = unframe(UNFRAMED, bytes("Hello: there\r\n\r\n{}"))
    assert.deepStrictEqual([state.broken, messages], [true, []])
    assert.deepStrictEqual(unframe(state, frame("{}"))[1], [])
    assert.isTrue(unframe(UNFRAMED, bytes("x".repeat(9000)))[0].broken)
    assert.isTrue(unframe(UNFRAMED, bytes("Content-Length: 99999999999\r\n\r\n"))[0].broken)
  })
})

describe("the language servers the board knows", () => {
  it("has one for a language by the protocol's name for it", () => {
    assert.strictEqual(serverFor("typescriptreact")?.id, "typescript")
    assert.strictEqual(serverFor("rust")?.name, "rust-analyzer")
    assert.strictEqual(serverFor("cpp")?.id, "clangd")
    assert.isNull(serverFor("markdown"))
    // rust-analyzer builds into the thread's folder, not the repository.
    assert.deepStrictEqual(serverFor("rust")?.options?.({ repo: "/r", work: "/w" }), { cargo: { targetDir: "/w/.lsp/rust-target" } })
  })

  it("reads a package's major version", () => {
    assert.strictEqual(majorOf('{ "name": "typescript", "version": "7.0.2" }'), 7)
    assert.strictEqual(majorOf('{"version":"5.9.3"}'), 5)
    assert.isNull(majorOf("{}"))
  })
})
