import { assert, describe, it } from "@effect/vitest"
import { agentOf, assistantStart } from "./assistantStart.ts"

// HE-162: what a new conversation of the assistant or a routine starts with, by the agent its config runs.

const none = { assistant_model: null, assistant_effort: null }

describe("assistantStart", () => {
  it("a config's agent, and Claude Code for none", () => {
    assert.deepStrictEqual([agentOf(null), agentOf(undefined), agentOf({ agent: "codex" }), agentOf({ agent: "acp" })], ["claude", "claude", "codex", "acp"])
  })

  it("the profile's model and effort for its assistant, whatever the thread had", () => {
    const profile = { assistant_model: " gpt-6.1-sol ", assistant_effort: "high" as const }
    for (const was of [
      null,
      { agent: "claude" as const, model: "opus", effort: "max" as const },
      { agent: "codex" as const, model: "o5", effort: "low" as const },
    ]) {
      assert.deepStrictEqual(assistantStart({ profile, agent: "codex", was }), { model: "gpt-6.1-sol", effort: "high" })
    }
  })

  it("without the profile's, the thread's own on the same agent", () => {
    const was = { agent: "claude" as const, model: "opus", effort: "xhigh" as const }
    assert.deepStrictEqual(assistantStart({ profile: none, agent: "claude", was }), { model: "opus", effort: "xhigh" })
    assert.deepStrictEqual(assistantStart({ profile: null, agent: "claude", was }), { model: "opus", effort: "xhigh" })
  })

  it("one picked for another agent gives way to the defaults", () => {
    const was = { agent: "claude" as const, model: "opus", effort: "xhigh" as const }
    assert.deepStrictEqual(assistantStart({ profile: none, agent: "codex", was }), { model: null, effort: null })
    assert.deepStrictEqual(assistantStart({ profile: none, agent: "acp", was }), { model: null, effort: null })
    assert.deepStrictEqual(assistantStart({ profile: none, agent: "claude", was: { ...was, agent: "codex" } }), { model: null, effort: null })
  })

  it("only the profile's effort: the model is the thread's, or the default on another agent", () => {
    const profile = { assistant_model: "  ", assistant_effort: "medium" as const }
    const was = { agent: "codex" as const, model: "o5", effort: null }
    assert.deepStrictEqual(assistantStart({ profile, agent: "codex", was }), { model: "o5", effort: "medium" })
    assert.deepStrictEqual(assistantStart({ profile, agent: "claude", was }), { model: null, effort: "medium" })
    assert.deepStrictEqual(assistantStart({ profile, agent: "claude", was: null }), { model: null, effort: "medium" })
  })
})
