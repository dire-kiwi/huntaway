import { assert, describe, expect, it } from "@effect/vitest"
import { assistantOwner, assistantProjectOf, isProfileAssistant } from "@huntaway/client"
import { ProfileId, ProjectId } from "@huntaway/contracts"
import { assistantAgent, assistantPicksNow } from "../../src/components/settings/hosts/assistantPick"
import { href, parse } from "../../src/router"

const thread = (task_type: "assistant" | "routine" | null, project: string | null) => ({
  kind: "task" as const,
  task_type,
  profile_id: ProfileId.make("me"),
  assistant_project_id: project === null ? null : ProjectId.make(project),
})

describe("the assistant's picks in the profile form", () => {
  const claude = { id: "claude", agent: "claude" as const }
  const codex = { id: "codex", agent: "codex" as const }
  const picked = { model: "gpt-6.1-sol", effort: "xhigh" as const, agent: "codex" as const }

  it("starts on its pick among the profile's configs, else the first", () => {
    expect([
      assistantAgent([claude, codex], "codex"),
      assistantAgent([claude, codex], null),
      assistantAgent([codex, claude], ""),
      assistantAgent([], null),
    ]).toEqual(["codex", "claude", "codex", undefined])
  })

  it("keeps a model and effort while the assistant stays on their agent", () => {
    expect(assistantPicksNow(picked, assistantAgent([claude, codex], "codex"))).toEqual({ model: "gpt-6.1-sol", effort: "xhigh" })
  })

  it("drops them when its config is unticked, so it falls back to another agent", () => {
    expect(assistantPicksNow(picked, assistantAgent([claude], "codex"))).toEqual({ model: "", effort: null })
  })

  it("drops them when a reorder puts another agent's config first for the default", () => {
    const onDefault = { ...picked }
    expect(assistantPicksNow(onDefault, assistantAgent([codex, claude], null))).toEqual({ model: "gpt-6.1-sol", effort: "xhigh" })
    expect(assistantPicksNow(onDefault, assistantAgent([claude, codex], null))).toEqual({ model: "", effort: null })
  })
})

describe("a project's assistant", () => {
  it("has a page at /p/<project>/assistant", () => {
    assert.deepStrictEqual(parse("/p/abc/assistant"), { name: "projectAssistant", projectId: "abc" })
    assert.strictEqual(href({ name: "projectAssistant", projectId: "abc" }), "/p/abc/assistant")
    assert.deepStrictEqual(parse("/assistant/Default"), { name: "assistant", profile: "Default" })
  })

  it("is told from the profile's own assistant by its project", () => {
    assert.isTrue(isProfileAssistant(thread("assistant", null)))
    assert.isFalse(isProfileAssistant(thread("assistant", "web")))
    assert.strictEqual(assistantProjectOf(thread("assistant", "web")), "web")
    assert.isNull(assistantProjectOf(thread("assistant", null)))
    assert.isNull(assistantProjectOf(thread("routine", "web")))
  })

  it("names its project in the assistant calls", () => {
    assert.deepStrictEqual(assistantOwner(thread("assistant", null)), { profile_id: ProfileId.make("me") })
    assert.deepStrictEqual(assistantOwner(thread("assistant", "web")), { profile_id: ProfileId.make("me"), project_id: ProjectId.make("web") })
  })
})
