import { assert, describe, it } from "@effect/vitest"
import type { ImageGenerator } from "@huntaway/contracts"
import {
  codexEditPrompt,
  codexImagePrompt,
  disabledMcpServers,
  formatCodexImageFailure,
  isCodexSignedOut,
  orderedGenerators,
  parseCodexImageItem,
  pickCodexImage,
  pickGenerator,
} from "./codex.ts"
import { imagesInstructions } from "./ImageTools.ts"

// HE-167: pure parts of generating and editing images with GPT Image via `codex app-server`.

const set = (...items: ReadonlyArray<ImageGenerator>) => new Set<ImageGenerator>(items)

describe("codex image generation", () => {
  it("builds generation and edit prompts with delimited descriptions and optional aspect ratios", () => {
    const gen = codexImagePrompt("a red barn", "16:9")
    assert.include(gen, "<image_description>\na red barn\n</image_description>")
    assert.include(gen, "Aspect ratio: 16:9.")
    assert.notInclude(codexImagePrompt("a red barn", null), "Aspect ratio")

    const edit = codexEditPrompt("/tmp/work/source.png", "add snow", "1:1")
    assert.include(edit, "/tmp/work/source.png")
    assert.include(edit, "<image_description>\nadd snow\n</image_description>")
    assert.include(edit, "Aspect ratio: 1:1.")
    assert.notInclude(codexEditPrompt("/tmp/work/source.png", "add snow", null), "Aspect ratio")
  })

  it("disables every MCP server returned by config/read", () => {
    assert.deepStrictEqual(disabledMcpServers({ config: { mcp_servers: { huntaway: {}, linear: {} } } }), {
      huntaway: { enabled: false },
      linear: { enabled: false },
    })
    assert.deepStrictEqual(disabledMcpServers(null), {})
    assert.deepStrictEqual(disabledMcpServers({ config: {} }), {})
  })

  it("detects signed-out Codex accounts from account/read", () => {
    assert.isTrue(isCodexSignedOut({ account: null, requiresOpenaiAuth: true }))
    assert.isFalse(isCodexSignedOut({ account: { type: "chatgpt" }, requiresOpenaiAuth: true }))
    assert.isFalse(isCodexSignedOut({ account: null, requiresOpenaiAuth: false }))
    assert.isFalse(isCodexSignedOut(null))
  })

  it("parses imageGeneration items and picks the last image over earlier failures", () => {
    assert.isNull(parseCodexImageItem({ type: "agentMessage", text: "hi" }))
    const failed = parseCodexImageItem({
      type: "imageGeneration",
      status: "failed",
      failure: { type: "usageLimitExceeded", limitId: "img", resetsAt: null },
      result: "",
    })
    assert.deepStrictEqual(failed, {
      status: "failed",
      result: null,
      savedPath: null,
      failure: "Codex image generation usage limit exceeded",
    })
    const ok = parseCodexImageItem({
      type: "imageGeneration",
      status: "completed",
      result: "iVBORw0KGgo=",
      savedPath: "/tmp/out.png",
      failure: null,
    })
    assert.deepStrictEqual(ok, {
      status: "completed",
      result: "iVBORw0KGgo=",
      savedPath: "/tmp/out.png",
      failure: null,
    })
    if (failed === null || ok === null) {
      assert.fail("expected parsed imageGeneration items")
      return
    }
    assert.strictEqual(pickCodexImage([failed, ok]), ok)
    assert.strictEqual(pickCodexImage([failed]), failed)
    assert.isNull(pickCodexImage([]))
    assert.strictEqual(formatCodexImageFailure({ type: "policy", message: "blocked" }), "blocked")
    assert.isNull(formatCodexImageFailure(null))
  })

  it("picks the generator strictly for overrides, with host preference and automatic fallback otherwise", () => {
    const both = set("antigravity", "gpt_image")
    const onlyAgy = set("antigravity")
    const onlyGpt = set("gpt_image")
    const none = set()

    // Automatic (no preference): Antigravity first, else GPT Image.
    assert.strictEqual(pickGenerator(null, null, both), "antigravity")
    assert.strictEqual(pickGenerator(null, null, onlyAgy), "antigravity")
    assert.strictEqual(pickGenerator(null, null, onlyGpt), "gpt_image")
    assert.isNull(pickGenerator(null, null, none))

    // Host preference: honoured when available, falls back when only the other is available.
    assert.strictEqual(pickGenerator(null, "gpt_image", both), "gpt_image")
    assert.strictEqual(pickGenerator(null, "gpt_image", onlyAgy), "antigravity")
    assert.strictEqual(pickGenerator(null, "antigravity", onlyGpt), "gpt_image")

    // Explicit per-call override: strict, never silently switches.
    assert.strictEqual(pickGenerator("gpt_image", "antigravity", both), "gpt_image")
    assert.strictEqual(pickGenerator("antigravity", "gpt_image", both), "antigravity")
    assert.isNull(pickGenerator("gpt_image", null, onlyAgy))
    assert.isNull(pickGenerator("antigravity", null, onlyGpt))

    assert.deepStrictEqual(orderedGenerators(null, both), ["antigravity", "gpt_image"])
    assert.deepStrictEqual(orderedGenerators("gpt_image", both), ["gpt_image", "antigravity"])
    assert.deepStrictEqual(orderedGenerators("gpt_image", onlyAgy), ["antigravity"])
  })

  it("tailors tool instructions to the available generators", () => {
    assert.include(imagesInstructions(["antigravity"]), "with Antigravity")
    assert.notInclude(imagesInstructions(["antigravity"]), "generator:")
    assert.include(imagesInstructions(["gpt_image"]), "with GPT Image (Codex)")
    assert.include(imagesInstructions(["gpt_image", "antigravity"]), 'with GPT Image (Codex) by default, or Antigravity (pass `generator: "antigravity"`)')
    assert.include(imagesInstructions(["antigravity", "gpt_image"]), 'with Antigravity by default, or GPT Image (Codex) (pass `generator: "gpt_image"`)')
  })
})
