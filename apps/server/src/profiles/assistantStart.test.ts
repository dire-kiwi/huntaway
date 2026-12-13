import { assert, describe, it } from "@effect/vitest"
import { agentOf, assistantStart } from "./assistantStart.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const none = { assistant_model: null, assistant_effort: null }

describe("assistantStart", () => {
  it("a config's agent, and Claude Code for none", () => {
    eq([agentOf(null), agentOf(undefined), agentOf({ agent: "codex" }), agentOf({ agent: "acp" })], ["claude", "claude", "codex", "acp"])
  })
  it("the profile's model and effort for its assistant, whatever the thread had", () => {
    const profile = { assistant_model: " gpt-6.1-sol ", assistant_effort: "high" as const }
    const cases = [null, { agent: "claude" as const, model: "opus", effort: "max" as const }, { agent: "codex" as const, model: "o5", effort: "low" as const }]
    for (const was of cases) eq(assistantStart({ profile, agent: "codex", was }), { model: "gpt-6.1-sol", effort: "high" })
  })
  it("without the profile's, the thread's own on the same agent", () => {
    const was = { agent: "claude" as const, model: "opus", effort: "xhigh" as const }
    for (const profile of [none, null]) eq(assistantStart({ profile, agent: "claude", was }), { model: "opus", effort: "xhigh" })
  })
  it("one picked for another agent gives way to the defaults", () => {
    const was = { agent: "claude" as const, model: "opus", effort: "xhigh" as const }
    const cases = [
      ["codex", was],
      ["acp", was],
      ["claude", { ...was, agent: "codex" as const }],
    ] as const
    for (const [agent, w] of cases) eq(assistantStart({ profile: none, agent, was: w }), { model: null, effort: null })
  })
  it("only the profile's effort: the model is the thread's, or the default on another agent", () => {
    const profile = { assistant_model: "  ", assistant_effort: "medium" as const }
    const was = { agent: "codex" as const, model: "o5", effort: null }
    eq(assistantStart({ profile, agent: "codex", was }), { model: "o5", effort: "medium" })
    for (const w of [was, null]) eq(assistantStart({ profile, agent: "claude", was: w }), { model: null, effort: "medium" })
  })
})
