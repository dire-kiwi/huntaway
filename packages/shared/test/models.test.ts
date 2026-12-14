import { assert, describe, it } from "vite-plus/test"
import { CODEX_MODEL_ALIASES, isClaudeModel, isCodexAlias, isCodexModel, latestCodexModelForAlias } from "../src/models.ts"

describe("models", () => {
  it("classifies Claude models, Codex models, and Codex aliases", () => {
    assert.deepStrictEqual(CODEX_MODEL_ALIASES, ["sol", "astra", "terra", "luna"])
    for (const m of ["fable", "opus", "sonnet", "haiku", "default", "opusplan", "claude-opus-5-5", "  OPUS  "]) {
      assert.isTrue(isClaudeModel(m), m)
      assert.isFalse(isCodexModel(m), m)
      assert.isFalse(isCodexAlias(m), m)
    }
    for (const m of ["gpt-6.3-astra", "gpt-5.5", "codex-mini", "o3", "o4-mini", " GPT-6.1-SOL "]) {
      assert.isTrue(isCodexModel(m), m)
      assert.isFalse(isClaudeModel(m), m)
      assert.isFalse(isCodexAlias(m), m)
    }
    for (const m of ["astra", "sol", "terra", "luna", " ASTRA "]) {
      assert.isTrue(isCodexAlias(m), m)
      assert.isFalse(isClaudeModel(m), m)
      assert.isFalse(isCodexModel(m), m)
    }
    for (const m of ["gemini-3-pro", "custom-model", ""]) {
      assert.isFalse(isClaudeModel(m), m)
      assert.isFalse(isCodexModel(m), m)
      assert.isFalse(isCodexAlias(m), m)
    }
  })

  it("resolves Codex aliases to the highest versioned matching model", () => {
    const models = [{ id: "gpt-6-astra" }, { id: "gpt-6.3-astra" }, { id: "gpt-6.10-astra" }, { id: "gpt-6.1-sol" }]
    assert.deepStrictEqual(latestCodexModelForAlias(models, "astra"), { id: "gpt-6.10-astra" })
    assert.deepStrictEqual(latestCodexModelForAlias(models, " SOL "), { id: "gpt-6.1-sol" })
    assert.isUndefined(latestCodexModelForAlias(models, "luna"))
    assert.isUndefined(latestCodexModelForAlias(models, "opus"))
  })
})
