import { describe, expect, it } from "@effect/vitest"
import { assistantAgent, assistantPicksNow } from "../../src/components/settings/hosts/assistantPick"

// HE-162: the profile form's assistant model and effort go with the agent they were picked for.

const claude = { id: "claude", agent: "claude" as const }
const codex = { id: "codex", agent: "codex" as const }
const picked = { model: "gpt-6.1-sol", effort: "xhigh" as const, agent: "codex" as const }

describe("the assistant's picks in the profile form", () => {
  it("starts on its pick among the profile's configs, else the first", () => {
    expect(assistantAgent([claude, codex], "codex")).toBe("codex")
    expect(assistantAgent([claude, codex], null)).toBe("claude")
    expect(assistantAgent([codex, claude], "")).toBe("codex")
    expect(assistantAgent([], null)).toBeUndefined()
  })

  it("keeps a model and effort while the assistant stays on their agent", () => {
    expect(assistantPicksNow(picked, assistantAgent([claude, codex], "codex"))).toEqual({ model: "gpt-6.1-sol", effort: "xhigh" })
  })

  it("drops them when its config is unticked, so it falls back to another agent", () => {
    // Codex unticked: the pick is gone, and the assistant starts on Claude Code.
    expect(assistantPicksNow(picked, assistantAgent([claude], "codex"))).toEqual({ model: "", effort: null })
  })

  it("drops them when a reorder puts another agent's config first for the default", () => {
    const onDefault = { ...picked }
    expect(assistantPicksNow(onDefault, assistantAgent([codex, claude], null))).toEqual({ model: "gpt-6.1-sol", effort: "xhigh" })
    expect(assistantPicksNow(onDefault, assistantAgent([claude, codex], null))).toEqual({ model: "", effort: null })
  })
})
