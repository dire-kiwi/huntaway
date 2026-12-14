import { assert, describe, expect, it } from "vite-plus/test"
import { browserUrl, generatedImage, isAntigravity, PANE_MAX_PARTS, PANE_PART, PaneJoin, paneParts } from "../src/misc.ts"

describe("isAntigravity", () => {
  it("knows an Antigravity config by its program", () => {
    for (const command of [undefined, null, "agy acp", "/opt/google/agy acp --verbose", "antigravity acp"])
      assert.isTrue(isAntigravity({ agent: "acp", command }), `${command}`)
    assert.isFalse(isAntigravity({ agent: "acp", command: "my-agent --acp" }))
    assert.isFalse(isAntigravity({ agent: "claude", command: null }))
  })
})

describe("browserUrl", () => {
  it("normalizes ports and hosts and allows http(s) only", () => {
    for (const [input, expected] of [
      ["5173", "http://localhost:5173/"],
      [":3000", "http://localhost:3000/"],
      ["8080/api/health", "http://localhost:8080/api/health"],
      ["localhost:8080/x", "http://localhost:8080/x"],
      ["192.168.1.4:9000", "http://192.168.1.4:9000/"],
      ["example.com", "https://example.com/"],
      ["http://example.com/a?b=1", "http://example.com/a?b=1"],
    ] as const)
      expect(browserUrl(input)).toBe(expected)
    for (const bad of ["", "two words", "file:///etc/passwd", "javascript:alert(1)", "mailto:a@b.c"]) expect(browserUrl(bad)).toBeNull()
  })
})

describe("generatedImage", () => {
  const ID = "0123456789abcdef0123456789abcdef"
  it("finds the attachment the answer names and rejects non-images", () => {
    const answer = `[image]\nImage ${ID} is in the gallery.\nA copy you can use: /tmp/t/images/01234567-barn.jpg\n(Kept as /data/attachments/${ID}/barn.jpg.)`
    assert.deepStrictEqual(generatedImage(answer), { id: ID, name: "barn.jpg" })
    assert.deepStrictEqual(generatedImage(`C:\\data\\attachments\\${ID}\\barn.png`), { id: ID, name: "barn.png" })
    assert.isNull(generatedImage("Antigravity made no image."))
    assert.isNull(generatedImage(`/data/attachments/${ID}/page.html`))
  })
})

const joined = (frames: ReadonlyArray<string | Uint8Array>) => {
  const join = new PaneJoin()
  return frames.flatMap((f) => {
    const whole = join.push(f)
    return whole === undefined ? [] : [whole]
  })
}

describe("paneParts", () => {
  it("passes small messages through, splits/rejoins large UTF-8 ones, and enforces max parts", () => {
    expect(paneParts('{"id":1,"result":{}}')).toEqual(['{"id":1,"result":{}}'])
    expect(joined(['{"id":1,"result":{}}'])).toEqual(['{"id":1,"result":{}}'])
    const text = JSON.stringify({ id: 7, result: { value: "é😀x".repeat(PANE_PART / 2) } })
    const parts = paneParts(text) ?? []
    expect(parts[0]).toBe(`{"parts":${parts.length - 1}}`)
    expect(parts.length - 1).toBeGreaterThan(2)
    expect(parts.slice(1).every((p) => p instanceof Uint8Array && p.byteLength <= PANE_PART)).toBe(true)
    expect(joined(parts)).toEqual([text])
    const big = JSON.stringify({ id: 2, result: { value: "a".repeat(PANE_PART * 2) } })
    const event = '{"method":"Page.loadEventFired","params":{}}'
    expect(joined([event, ...(paneParts(big) ?? []), event])).toEqual([event, big, event])
    expect(paneParts("a".repeat(PANE_PART * PANE_MAX_PARTS + 1))).toBeNull()
  })
})
