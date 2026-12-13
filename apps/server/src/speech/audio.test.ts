import { assert, describe, it } from "@effect/vitest"
import { joinTexts, MAX_PCM_BYTES, MIN_PCM_BYTES, pcmProblem, pcmToFloat, splitAtPauses } from "./audio.ts"

describe("a dictation's audio", () => {
  it("validates 16-bit PCM bounds, decodes LE floats, splits at pauses, and joins text", () => {
    assert.deepStrictEqual(
      [0, 3, MAX_PCM_BYTES + 2, MIN_PCM_BYTES - 2, MIN_PCM_BYTES, MAX_PCM_BYTES].map((n) => pcmProblem(new Uint8Array(n))),
      ["the recording is empty", "the recording isn't 16-bit PCM", "the recording is longer than 5 minutes", "the recording is too short", null, null],
    )
    assert.deepStrictEqual([...pcmToFloat(new Uint8Array([0x00, 0x80, 0x00, 0x00, 0x00, 0x40, 0xff, 0x7f]))], [-1, 0, 0.5, 32767 / 32768])
    const pcm = new Float32Array(10_000).map((_, i) => (i >= 7000 && i < 7400 ? 0 : 0.5))
    const pieces = splitAtPauses(pcm, 8000)
    const first = pieces[0]?.length ?? 0
    assert.strictEqual(pieces.length, 2)
    assert.isAtLeast(first, 7000)
    assert.isAtMost(first, 7400)
    assert.strictEqual(
      pieces.reduce((n, p) => n + p.length, 0),
      pcm.length,
    )
    assert.strictEqual(splitAtPauses(pcm, 20_000).length, 1)
    const many = splitAtPauses(new Float32Array(100_000).fill(0.1), 8000)
    assert.isTrue(many.every((p) => p.length <= 8000))
    assert.strictEqual(
      many.reduce((n, p) => n + p.length, 0),
      100_000,
    )
    assert.strictEqual(joinTexts([" Hello there. ", "", "How are you? "]), "Hello there. How are you?")
  })
})
