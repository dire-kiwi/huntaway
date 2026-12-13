import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber } from "effect"
import { SqlClient } from "effect/sql"
import type { RequestId } from "@huntaway/contracts"
import { TaskId } from "@huntaway/contracts"
import { fakeAgent, TestMcp } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { McpHooks } from "../McpHooks.ts"
import { Permissions } from "../../permissions/Permissions.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { HostSettings } from "../../settings/HostSettings.ts"
import { agentOf, agentOn, at, err, grant, list, ok, profile, project, setTask, settingsCall, str, task } from "./tests/board.ts"

const AT = "2026-11-12T00:00:00.000Z"

/** Wait until call `id` is waiting on a permission approval and return its request id. */
const asked = (id: string) => Effect.flatMap(Permissions, (p) => p.asking(id))

const answer = (request: RequestId, allow: boolean) =>
  Effect.flatMap(Permissions, (p) => p.answer(request, { decision: allow ? "allow" : "deny" }, "user")).pipe(Effect.orDie)

let seq = 0
const answered = (agent: FakeAgent, tool: string, args: unknown, allow: boolean) =>
  Effect.gen(function* () {
    const id = `settings-ask-${++seq}`
    const running = yield* Effect.forkChild(settingsCall(agent, tool, args, id))
    const request = yield* asked(id)
    yield* answer(request, allow)
    return { result: yield* Fiber.join(running), request }
  })

const pendingCount = Effect.map(
  Effect.flatMap(Permissions, (p) => p.approvals),
  (all) => all.filter((a) => a.status === "pending").length,
)

const testMcp = () => TestMcp(McpHooks.layerPermissions)

const skillDoc = (name: string, body = "Use this skill.") => `---\nname: ${name}\ndescription: Test skill\n---\n${body}\n`

describe("settings MCP tools (HE-164)", () => {
  it.effect("refuses non-assistant callers (regular tasks, routines, reviewers) on every settings tool", () =>
    Effect.gen(function* () {
      const p = yield* profile("personal")
      const kiw = yield* project(p, "kiwicd", "KIW")
      const worker = yield* agentOn(yield* task(kiw, "Regular"))
      const sql = yield* SqlClient.SqlClient
      const routineId = TaskId.make("routine-1")
      yield* sql`INSERT INTO tasks (id, profile_id, title, status, task_type, number, last_activity_at, created_at, updated_at)
        VALUES (${routineId}, ${p.id}, 'Routine', 'todo', 'routine', 2, ${AT}, ${AT}, ${AT})`.pipe(Effect.orDie)
      const routine = yield* fakeAgent({ task: routineId })
      const reviewId = TaskId.make("review-1")
      yield* sql`INSERT INTO tasks (id, profile_id, project_id, title, kind, status, number, last_activity_at, created_at, updated_at)
        VALUES (${reviewId}, ${p.id}, ${kiw.id}, 'Review', 'review', 'todo', 0, ${AT}, ${AT}, ${AT})`.pipe(Effect.orDie)
      const reviewer = yield* fakeAgent({ task: reviewId })

      for (const caller of [worker, routine, reviewer]) {
        assert.include(err(yield* settingsCall(caller, "get_host_settings", {})), "only available to the profile's assistant")
        assert.include(err(yield* settingsCall(caller, "list_profiles", {})), "only available to the profile's assistant")
        assert.include(err(yield* settingsCall(caller, "list_projects", {})), "only available to the profile's assistant")
        assert.include(err(yield* settingsCall(caller, "get_agent_tools", {})), "only available to the profile's assistant")
        assert.include(err(yield* settingsCall(caller, "update_host_settings", { default_model: "opus" })), "only available to the profile's assistant")
      }
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("in plan mode, allows read-only settings tools and refuses mutating ones", () =>
    Effect.gen(function* () {
      const p = yield* profile("personal")
      const kiw = yield* project(p, "kiwicd", "KIW")
      const me = yield* agentOf(p)
      yield* setTask(me.run.task_id, { permission_mode: "plan" })

      assert.isDefined(ok(yield* settingsCall(me, "get_host_settings", {}))["settings"])
      assert.strictEqual(list(yield* settingsCall(me, "list_profiles", {})).length, 1)
      assert.isDefined(ok(yield* settingsCall(me, "get_approval_rules", {}))["rules"])
      assert.strictEqual(list(yield* settingsCall(me, "list_projects", {})).length, 1)
      assert.strictEqual(ok(yield* settingsCall(me, "get_project", { project_id: kiw.key }))["key"], "KIW")
      assert.isDefined(ok(yield* settingsCall(me, "get_agent_tools", {}))["skills"])

      assert.include(err(yield* settingsCall(me, "update_host_settings", { default_model: "opus" })), "plan mode")
      assert.include(err(yield* settingsCall(me, "update_profile", { default_model: "opus" })), "plan mode")
      assert.include(err(yield* settingsCall(me, "update_project", { project_id: kiw.key, model: "opus" })), "plan mode")
      assert.include(err(yield* settingsCall(me, "add_skill", { content: skillDoc("plan-skill") })), "plan mode")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("reads and updates global host settings; risky fields ask for user approval", () =>
    Effect.gen(function* () {
      const p = yield* profile("personal")
      const me = yield* agentOf(p)

      const initial = ok(yield* settingsCall(me, "get_host_settings", {}))
      assert.isDefined(initial["settings"])
      assert.isDefined(initial["available_experiments"])
      assert.isDefined(initial["default_prompts"])
      assert.isDefined(initial["agent_configs"])

      // Safe changes apply immediately without asking.
      const updated = ok(
        yield* settingsCall(me, "update_host_settings", {
          default_model: "claude-opus-4-6",
          default_effort: "high",
          image_generator: "gpt_image",
          release_prereleases: true,
          settings_sync: false,
          enable_experiments: ["a2ui"],
        }),
      )
      assert.strictEqual(updated["default_model"], "claude-opus-4-6")
      assert.strictEqual(updated["default_effort"], "high")
      assert.strictEqual(updated["image_generator"], "gpt_image")
      assert.strictEqual(updated["release_prereleases"], true)
      assert.strictEqual(updated["settings_sync"], false)
      assert.isTrue(Array.isArray(updated["experiments"]) && updated["experiments"].includes("a2ui"))
      assert.strictEqual(yield* pendingCount, 0)

      // Disable experiment & clear nullable field.
      const cleared = ok(yield* settingsCall(me, "update_host_settings", { disable_experiments: ["a2ui"], default_model: "", image_generator: "" }))
      assert.isNull(cleared["default_model"])
      assert.isNull(cleared["image_generator"])
      assert.isTrue(Array.isArray(cleared["experiments"]) && !cleared["experiments"].includes("a2ui"))
      assert.include(err(yield* settingsCall(me, "update_host_settings", {})), "nothing to change")

      // Risky change: denied leaves settings untouched; approved applies it.
      const denied = yield* answered(me, "update_host_settings", { default_permission_mode: "bypassPermissions", reason: "Speed" }, false)
      assert.include(err(denied.result), "denied")
      assert.notStrictEqual((yield* (yield* HostSettings).get).default_permission_mode, "bypassPermissions")

      const approved = yield* answered(
        me,
        "update_host_settings",
        { default_permission_mode: "acceptEdits", terminal_tools: [{ name: "lazygit", command: "lazygit" }], reason: "Enable" },
        true,
      )
      const approvedVal = ok(approved.result)
      assert.strictEqual(approvedVal["default_permission_mode"], "acceptEdits")
      const termTools = approvedVal["terminal_tools"]
      assert.isTrue(Array.isArray(termTools) && termTools.length === 1)
    }).pipe(Effect.provide(testMcp())),
  )

  it.effect("enforces agent_access across profiles, asks approval on risky profile fields, and manages approval rules", () =>
    Effect.gen(function* () {
      const p = yield* profile("personal")
      const work = yield* profile("work")
      const me = yield* agentOf(p)

      // Another profile that hasn't granted agent_access is hidden from list_profiles and refused by every profile tool.
      const beforeGrant = list(yield* settingsCall(me, "list_profiles", {}))
      assert.strictEqual(beforeGrant.length, 1)
      assert.strictEqual(beforeGrant[0]?.["name"], "personal")
      assert.strictEqual(beforeGrant[0]?.["is_own"], true)

      for (const blocked of [
        yield* settingsCall(me, "update_profile", { profile: work.name, name: "Hijacked", default_model: "opus" }),
        yield* settingsCall(me, "update_profile", { profile: work.id, agent_access: ["personal"] }),
        yield* settingsCall(me, "get_approval_rules", { profile: work.name }),
        yield* settingsCall(me, "set_approval_rules", { profile: work.name, rules: [{ tool: "Bash", decision: "allow" }] }),
        yield* settingsCall(me, "set_agent_tool_switch", { scope: "profile", scope_id: work.name, item_id: "s1", enabled: false }),
      ]) {
        assert.include(err(blocked), "doesn't let agents in profile personal use it")
      }
      assert.strictEqual((yield* (yield* Profiles).get(work.id).pipe(Effect.orDie)).name, "work")
      assert.strictEqual(yield* pendingCount, 0)

      // Once `work` grants agent_access to `personal`, it becomes reachable.
      yield* grant(work, ["personal"])
      const afterGrant = list(yield* settingsCall(me, "list_profiles", {}))
      assert.strictEqual(afterGrant.length, 2)
      assert.strictEqual(afterGrant.find((x) => x["name"] === "personal")?.["is_own"], true)
      assert.strictEqual(afterGrant.find((x) => x["name"] === "work")?.["is_own"], false)

      // Safe profile fields apply immediately.
      const safe = ok(yield* settingsCall(me, "update_profile", { default_model: "sonnet", merge_approval: true, tint: "#7c7cf8" }))
      assert.strictEqual(safe["default_model"], "sonnet")
      assert.strictEqual(safe["merge_approval"], true)
      assert.strictEqual(safe["tint"], "#7c7cf8")
      assert.strictEqual(yield* pendingCount, 0)

      // Risky profile fields ask the user first: agent_access, clone_dir, assistant_host, assistant_config_id, threads_config_id.
      const deniedProfile = yield* answered(me, "update_profile", { profile: work.name, agent_access: ["*"], reason: "Open access" }, false)
      assert.include(err(deniedProfile.result), "denied")
      const approvedProfile = yield* answered(me, "update_profile", { profile: work.name, agent_access: ["personal", "lab"], reason: "Share" }, true)
      assert.deepStrictEqual(ok(approvedProfile.result)["agent_access"], ["lab", "personal"])

      for (const riskyPatch of [
        { clone_dir: "/tmp/clones", reason: "Change clone folder" },
        { assistant_host: "other-host", reason: "Move assistant" },
        { assistant_config_id: "cfg-1", reason: "Switch assistant login" },
        { threads_config_id: "cfg-2", reason: "Switch threads login" },
      ]) {
        const denied = yield* answered(me, "update_profile", riskyPatch, false)
        assert.include(err(denied.result), "denied")
      }
      const approvedCloneDir = yield* answered(me, "update_profile", { clone_dir: "/tmp/clones", reason: "Set clone dir" }, true)
      assert.strictEqual(ok(approvedCloneDir.result)["clone_dir"], "/tmp/clones")

      // Approval rules: reading is free; writing always asks approval.
      const initialRules = ok(yield* settingsCall(me, "get_approval_rules", {}))
      assert.isTrue(Array.isArray(initialRules["rules"]))

      const deniedRules = yield* answered(me, "set_approval_rules", { rules: [{ tool: "Bash", decision: "ask" }], reason: "Guard shell" }, false)
      assert.include(err(deniedRules.result), "denied")

      const approvedRules = yield* answered(me, "set_approval_rules", { rules: [{ tool: "Bash", decision: "ask" }], expiry_minutes: 45 }, true)
      assert.deepStrictEqual(ok(approvedRules.result)["rules"], [{ tool: "Bash", decision: "ask" }])
      assert.strictEqual(ok(approvedRules.result)["expiry_minutes"], 45)
    }).pipe(Effect.provide(testMcp())),
  )

  it.effect("lists, inspects, archives and updates extended project settings", () =>
    Effect.gen(function* () {
      const p = yield* profile("personal")
      const kiw = yield* project(p, "kiwicd", "KIW")
      const me = yield* agentOf(p)

      const updated = ok(
        yield* settingsCall(me, "update_project", {
          project_id: kiw.key,
          output_style: "concise",
          pull_requests: false,
          watch_pull_requests: "failures",
          pr_preview_url: "https://preview.example.com/{pr}",
          merge_approval: true,
          require_pr_approval: true,
          done_when_merged: false,
        }),
      )
      assert.strictEqual(updated["output_style"], "concise")
      assert.strictEqual(updated["pull_requests"], false)
      assert.strictEqual(updated["watch_pull_requests"], "failures")
      assert.strictEqual(updated["pr_preview_url"], "https://preview.example.com/{pr}")
      assert.strictEqual(updated["merge_approval"], true)
      assert.strictEqual(updated["require_pr_approval"], true)
      assert.strictEqual(updated["done_when_merged"], false)

      // Archiving hides the project from default list_projects unless include_archived is true.
      const archived = ok(yield* settingsCall(me, "update_project", { project_id: kiw.key, archived: true }))
      assert.strictEqual(archived["archived"], true)
      assert.strictEqual(list(yield* settingsCall(me, "list_projects", {})).length, 0)
      assert.strictEqual(list(yield* settingsCall(me, "list_projects", { include_archived: true })).length, 1)

      // Unarchive and check risky github_account requires approval.
      assert.strictEqual(ok(yield* settingsCall(me, "update_project", { project_id: kiw.key, archived: false }))["archived"], false)
      const deniedGh = yield* answered(me, "update_project", { project_id: kiw.key, github_account: "octo", reason: "Use octo" }, false)
      assert.include(err(deniedGh.result), "didn't approve")
      const approvedGh = yield* answered(me, "update_project", { project_id: kiw.key, github_account: "octo", reason: "Use octo" }, true)
      assert.strictEqual(ok(approvedGh.result)["github_account"], "octo")
    }).pipe(Effect.provide(testMcp())),
  )

  it.effect("manages global and per-project skills and MCP servers with approval on MCP server changes", () =>
    Effect.gen(function* () {
      const p = yield* profile("personal")
      const kiw = yield* project(p, "kiwicd", "KIW")
      const me = yield* agentOf(p)

      // Add, update, switch and remove a global skill (no approval needed).
      const addedSkill = ok(yield* settingsCall(me, "add_skill", { content: skillDoc("my-skill", "First body") }))
      const skillId = str(addedSkill, "id")
      const updatedSkill = ok(yield* settingsCall(me, "update_skill", { id: skillId, content: skillDoc("my-skill", "Second body"), enabled: false }))
      assert.strictEqual(updatedSkill["enabled"], false)

      const switched = ok(yield* settingsCall(me, "set_agent_tool_switch", { scope: "project", scope_id: kiw.key, item_id: skillId, enabled: false }))
      assert.strictEqual(switched["ok"], true)

      const projTools = ok(yield* settingsCall(me, "update_project_agent_tools", { project_id: kiw.key, disabled_skills: [skillId] }))
      assert.deepStrictEqual(projTools["disabled_skills"], [skillId])

      const globalView = ok(yield* settingsCall(me, "get_agent_tools", {}))
      assert.isTrue(Array.isArray(globalView["skills"]) && globalView["skills"].some((s) => at(s, "id") === skillId))

      const projView = ok(yield* settingsCall(me, "get_agent_tools", { project_id: kiw.key }))
      assert.deepStrictEqual(projView["disabled_skills"], [skillId])

      assert.strictEqual(ok(yield* settingsCall(me, "remove_skill", { id: skillId }))["ok"], true)
      assert.strictEqual(yield* pendingCount, 0)

      // Adding, updating, enabling and removing MCP servers always ask user approval.
      const deniedAdd = yield* answered(
        me,
        "add_mcp_server",
        { name: "sentry", config: { type: "http", url: "https://mcp.sentry.dev" }, enabled: false, reason: "Error tracking" },
        false,
      )
      assert.include(err(deniedAdd.result), "denied")

      const addedServer = ok(
        (yield* answered(
          me,
          "add_mcp_server",
          { name: "sentry", config: { type: "http", url: "https://mcp.sentry.dev" }, enabled: false, reason: "Error tracking" },
          true,
        )).result,
      )
      const serverId = str(addedServer, "id")
      assert.strictEqual(addedServer["name"], "sentry")

      // Enabling a global MCP server via switch asks approval too.
      const deniedEnable = yield* answered(
        me,
        "set_agent_tool_switch",
        { scope: "profile", scope_id: p.name, item_id: serverId, enabled: true, reason: "Enable sentry" },
        false,
      )
      assert.include(err(deniedEnable.result), "denied")
      const enabledServer = yield* answered(
        me,
        "set_agent_tool_switch",
        { scope: "profile", scope_id: p.name, item_id: serverId, enabled: true, reason: "Enable sentry" },
        true,
      )
      assert.strictEqual(ok(enabledServer.result)["ok"], true)

      // Update & remove MCP server ask approval.
      const updatedServer = yield* answered(me, "update_mcp_server", { id: serverId, auto_allow: true, reason: "Pre-approve sentry" }, true)
      assert.strictEqual(ok(updatedServer.result)["auto_allow"], true)

      const removedServer = yield* answered(me, "remove_mcp_server", { id: serverId, reason: "No longer needed" }, true)
      assert.strictEqual(ok(removedServer.result)["ok"], true)
    }).pipe(Effect.provide(testMcp())),
  )
})
