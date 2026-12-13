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

const set = (...items: ReadonlyArray<ImageGenerator>) => new Set<ImageGenerator>(items)

describe("codex image generation", () => {
  it("builds prompts, disables MCP servers, detects signed-out accounts, and parses image items", () => {
    const gen = codexImagePrompt("a red barn", "16:9")
    assert.isTrue(gen.includes("<image_description>\na red barn\n</image_description>") && gen.includes("Aspect ratio: 16:9."))
    assert.notInclude(codexImagePrompt("a red barn", null), "Aspect ratio")
    const edit = codexEditPrompt("/tmp/work/source.png", "add snow", "1:1")
    assert.isTrue(
      edit.includes("/tmp/work/source.png") && edit.includes("<image_description>\nadd snow\n</image_description>") && edit.includes("Aspect ratio: 1:1."),
    )
    assert.notInclude(codexEditPrompt("/tmp/work/source.png", "add snow", null), "Aspect ratio")

    assert.deepStrictEqual(disabledMcpServers({ config: { mcp_servers: { huntaway: {}, linear: {} } } }), {
      huntaway: { enabled: false },
      linear: { enabled: false },
    })
    assert.deepStrictEqual([disabledMcpServers(null), disabledMcpServers({ config: {} })], [{}, {}])
    assert.deepStrictEqual(
      [
        isCodexSignedOut({ account: null, requiresOpenaiAuth: true }),
        isCodexSignedOut({ account: { type: "chatgpt" }, requiresOpenaiAuth: true }),
        isCodexSignedOut({ account: null, requiresOpenaiAuth: false }),
        isCodexSignedOut(null),
      ],
      [true, false, false, false],
    )

    assert.isNull(parseCodexImageItem({ type: "agentMessage", text: "hi" }))
    const failed = parseCodexImageItem({
      type: "imageGeneration",
      status: "failed",
      failure: { type: "usageLimitExceeded", limitId: "img", resetsAt: null },
      result: "",
    })
    const ok = parseCodexImageItem({ type: "imageGeneration", status: "completed", result: "iVBORw0KGgo=", savedPath: "/tmp/out.png", failure: null })
    assert.deepStrictEqual(failed, { status: "failed", result: null, savedPath: null, failure: "Codex image generation usage limit exceeded" })
    assert.deepStrictEqual(ok, { status: "completed", result: "iVBORw0KGgo=", savedPath: "/tmp/out.png", failure: null })
    if (failed === null || ok === null) assert.fail("expected parsed imageGeneration items")
    assert.deepStrictEqual([pickCodexImage([failed, ok]), pickCodexImage([failed]), pickCodexImage([])], [ok, failed, null])
    assert.deepStrictEqual([formatCodexImageFailure({ type: "policy", message: "blocked" }), formatCodexImageFailure(null)], ["blocked", null])
  })

  it("picks and orders generators and tailors instructions", () => {
    const [both, onlyAgy, onlyGpt, none] = [set("antigravity", "gpt_image"), set("antigravity"), set("gpt_image"), set()]
    const cases: ReadonlyArray<readonly [ImageGenerator | null, ImageGenerator | null, ReadonlySet<ImageGenerator>, ImageGenerator | null]> = [
      [null, null, both, "antigravity"],
      [null, null, onlyAgy, "antigravity"],
      [null, null, onlyGpt, "gpt_image"],
      [null, null, none, null],
      [null, "gpt_image", both, "gpt_image"],
      [null, "gpt_image", onlyAgy, "antigravity"],
      [null, "antigravity", onlyGpt, "gpt_image"],
      ["gpt_image", "antigravity", both, "gpt_image"],
      ["antigravity", "gpt_image", both, "antigravity"],
      ["gpt_image", null, onlyAgy, null],
      ["antigravity", null, onlyGpt, null],
    ]
    for (const [override, pref, avail, want] of cases) assert.strictEqual(pickGenerator(override, pref, avail), want)
    assert.deepStrictEqual(orderedGenerators(null, both), ["antigravity", "gpt_image"])
    assert.deepStrictEqual(orderedGenerators("gpt_image", both), ["gpt_image", "antigravity"])
    assert.deepStrictEqual(orderedGenerators("gpt_image", onlyAgy), ["antigravity"])

    assert.isTrue(imagesInstructions(["antigravity"]).includes("with Antigravity") && !imagesInstructions(["antigravity"]).includes("generator:"))
    assert.include(imagesInstructions(["gpt_image"]), "with GPT Image (Codex)")
    assert.include(imagesInstructions(["gpt_image", "antigravity"]), 'with GPT Image (Codex) by default, or Antigravity (pass `generator: "antigravity"`)')
    assert.include(imagesInstructions(["antigravity", "gpt_image"]), 'with Antigravity by default, or GPT Image (Codex) (pass `generator: "gpt_image"`)')
  })
})
