import { assert, describe, it } from "vite-plus/test"
import { isAntigravity } from "../src/acp.ts"

describe("isAntigravity", () => {
  it("knows an Antigravity config by its program", () => {
    for (const command of [undefined, null, "agy acp", "/opt/google/agy acp --verbose", "antigravity acp"])
      assert.isTrue(isAntigravity({ agent: "acp", command }), `${command}`)
    assert.isFalse(isAntigravity({ agent: "acp", command: "my-agent --acp" }))
    assert.isFalse(isAntigravity({ agent: "claude", command: null }))
  })
})
