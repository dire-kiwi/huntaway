import { assert, describe, it } from "@effect/vitest"
import { assistantOwner, assistantProjectOf, isProfileAssistant } from "@huntaway/client"
import { ProfileId, ProjectId } from "@huntaway/contracts"
import { href, parse } from "../../src/router"

// HE-163: a project's own assistant: its page's route, and how the board tells it from the profile's.

const thread = (task_type: "assistant" | "routine" | null, project: string | null) => ({
  kind: "task" as const,
  task_type,
  profile_id: ProfileId.make("me"),
  assistant_project_id: project === null ? null : ProjectId.make(project),
})

describe("a project's assistant", () => {
  it("has a page at /p/<project>/assistant", () => {
    assert.deepStrictEqual(parse("/p/abc/assistant"), { name: "projectAssistant", projectId: "abc" })
    assert.strictEqual(href({ name: "projectAssistant", projectId: "abc" }), "/p/abc/assistant")
    // The profile's own is where it was.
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
