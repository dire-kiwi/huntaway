import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import type { Layer } from "effect"
import { SqlClient } from "effect/sql"
import { TaskId } from "@huntaway/contracts"
import { fakeAgent, TestMcp } from "@huntaway/testing"
import { McpHooks } from "../McpHooks.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { HostSettings } from "../../settings/HostSettings.ts"
import { pendingApprovals, settingsAsked } from "./tests/approvals.ts"
import { agentOn, at, boardSetup, deep, eq, err, grant, inc, ok, pick, profile, setTask, settingsCall, str, task } from "./tests/board.ts"

const AT = "2026-11-12T00:00:00.000Z"
const skillDoc = (name: string, body = "Use this skill.") => `---\nname: ${name}\ndescription: Test skill\n---\n${body}\n`
type McpEnv = Layer.Success<ReturnType<typeof TestMcp>>
type BoardCtx = Effect.Success<ReturnType<typeof boardSetup>>
const tSettings = <E>(name: string, fn: (ctx: BoardCtx) => Effect.Effect<void, E, McpEnv>, hooks = McpHooks.layerPermissions) =>
  it.effect(name, () => Effect.flatMap(boardSetup(), fn).pipe(Effect.provide(TestMcp(hooks))))

describe("settings MCP tools (HE-164)", () => {
  tSettings(
    "refuses non-assistant callers and enforces plan mode",
    Effect.fnUntraced(function* ({ p, proj: kiw, me, s }) {
      const worker = yield* agentOn(yield* task(kiw, "Regular"))
      const sql = yield* SqlClient.SqlClient
      const [routineId, reviewId] = [TaskId.make("routine-1"), TaskId.make("review-1")]
      yield* sql`INSERT INTO tasks (id, profile_id, title, status, task_type, number, last_activity_at, created_at, updated_at) VALUES (${routineId}, ${p.id}, 'Routine', 'todo', 'routine', 2, ${AT}, ${AT}, ${AT})`.pipe(
        Effect.orDie,
      )
      yield* sql`INSERT INTO tasks (id, profile_id, project_id, title, kind, status, number, last_activity_at, created_at, updated_at) VALUES (${reviewId}, ${p.id}, ${kiw.id}, 'Review', 'review', 'todo', 0, ${AT}, ${AT}, ${AT})`.pipe(
        Effect.orDie,
      )
      const calls = [
        ["get_host_settings", {}],
        ["list_profiles", {}],
        ["list_projects", {}],
        ["get_agent_tools", {}],
        ["update_host_settings", { default_model: "opus" }],
      ] as const
      for (const caller of [worker, yield* fakeAgent({ task: routineId }), yield* fakeAgent({ task: reviewId })]) {
        for (const [tool, args] of calls) inc(err(yield* settingsCall(caller, tool, args)), "only available to the profile's assistant")
      }

      yield* setTask(me.run.task_id, { permission_mode: "plan" })
      assert.isDefined((yield* s.ok("get_host_settings", {}))["settings"])
      eq((yield* s.list("list_profiles", {})).length, 1)
      assert.isDefined((yield* s.ok("get_approval_rules", {}))["rules"])
      eq((yield* s.list("list_projects", {})).length, 1)
      eq((yield* s.ok("get_project", { project_id: kiw.key }))["key"], "KIW")
      assert.isDefined((yield* s.ok("get_agent_tools", {}))["skills"])
      for (const [tool, args] of [
        ["update_host_settings", { default_model: "opus" }],
        ["update_profile", { default_model: "opus" }],
        ["update_project", { project_id: kiw.key, model: "opus" }],
        ["add_skill", { content: skillDoc("plan-skill") }],
      ] as const)
        inc(yield* s.err(tool, args), "plan mode")
    }),
    McpHooks.layerNone,
  )

  tSettings(
    "reads and updates global host settings; risky fields ask for user approval",
    Effect.fnUntraced(function* ({ me, s }) {
      const initial = yield* s.ok("get_host_settings", {})
      for (const k of ["settings", "available_experiments", "default_prompts", "agent_configs"]) assert.isDefined(initial[k])

      const updated = yield* s.ok("update_host_settings", {
        default_model: "claude-opus-4-6",
        default_effort: "high",
        image_generator: "gpt_image",
        release_prereleases: true,
        settings_sync: false,
        enable_experiments: ["a2ui"],
      })
      deep(pick(updated, "default_model", "default_effort", "image_generator", "release_prereleases", "settings_sync"), [
        "claude-opus-4-6",
        "high",
        "gpt_image",
        true,
        false,
      ])
      assert.isTrue(Array.isArray(updated["experiments"]) && updated["experiments"].includes("a2ui"))
      eq(yield* pendingApprovals, 0)

      const cleared = yield* s.ok("update_host_settings", { disable_experiments: ["a2ui"], default_model: "", image_generator: "" })
      deep(pick(cleared, "default_model", "image_generator"), [null, null])
      assert.isTrue(Array.isArray(cleared["experiments"]) && !cleared["experiments"].includes("a2ui"))
      inc(yield* s.err("update_host_settings", {}), "nothing to change")

      inc(err((yield* settingsAsked(me, "update_host_settings", { default_permission_mode: "bypassPermissions", reason: "Speed" }, false)).result), "denied")
      assert.notStrictEqual((yield* (yield* HostSettings).get).default_permission_mode, "bypassPermissions")

      const approved = ok(
        (yield* settingsAsked(
          me,
          "update_host_settings",
          { default_permission_mode: "acceptEdits", terminal_tools: [{ name: "lazygit", command: "lazygit" }], reason: "Enable" },
          true,
        )).result,
      )
      eq(approved["default_permission_mode"], "acceptEdits")
      assert.isTrue(Array.isArray(approved["terminal_tools"]) && approved["terminal_tools"].length === 1)
    }),
  )

  tSettings(
    "enforces agent_access across profiles, asks approval on risky profile fields, and manages approval rules",
    Effect.fnUntraced(function* ({ me, s }) {
      const work = yield* profile("work")
      const beforeGrant = yield* s.list("list_profiles", {})
      deep([beforeGrant.length, beforeGrant[0]?.["name"], beforeGrant[0]?.["is_own"]], [1, "personal", true])

      for (const [tool, args] of [
        ["update_profile", { profile: work.name, name: "Hijacked", default_model: "opus" }],
        ["update_profile", { profile: work.id, agent_access: ["personal"] }],
        ["get_approval_rules", { profile: work.name }],
        ["set_approval_rules", { profile: work.name, rules: [{ tool: "Bash", decision: "allow" }] }],
        ["set_agent_tool_switch", { scope: "profile", scope_id: work.name, item_id: "s1", enabled: false }],
      ] as const)
        inc(yield* s.err(tool, args), "doesn't let agents in profile personal use it")
      deep([(yield* (yield* Profiles).get(work.id).pipe(Effect.orDie)).name, yield* pendingApprovals], ["work", 0])

      yield* grant(work, ["personal"])
      const afterGrant = yield* s.list("list_profiles", {})
      deep(
        [afterGrant.length, afterGrant.find((x) => x["name"] === "personal")?.["is_own"], afterGrant.find((x) => x["name"] === "work")?.["is_own"]],
        [2, true, false],
      )

      const safe = yield* s.ok("update_profile", { default_model: "sonnet", merge_approval: true, tint: "#7c7cf8" })
      deep([...pick(safe, "default_model", "merge_approval", "tint"), yield* pendingApprovals], ["sonnet", true, "#7c7cf8", 0])

      const ask = (tool: string, args: unknown, allow: boolean) => settingsAsked(me, tool, args, allow)
      inc(err((yield* ask("update_profile", { profile: work.name, agent_access: ["*"], reason: "Open access" }, false)).result), "denied")
      deep(ok((yield* ask("update_profile", { profile: work.name, agent_access: ["personal", "lab"], reason: "Share" }, true)).result)["agent_access"], [
        "lab",
        "personal",
      ])
      for (const patch of [
        { clone_dir: "/tmp/clones", reason: "Change clone folder" },
        { assistant_host: "other-host", reason: "Move assistant" },
        { assistant_config_id: "cfg-1", reason: "Switch assistant login" },
        { threads_config_id: "cfg-2", reason: "Switch threads login" },
      ])
        inc(err((yield* ask("update_profile", patch, false)).result), "denied")
      eq(ok((yield* ask("update_profile", { clone_dir: "/tmp/clones", reason: "Set clone dir" }, true)).result)["clone_dir"], "/tmp/clones")

      assert.isTrue(Array.isArray((yield* s.ok("get_approval_rules", {}))["rules"]))
      inc(err((yield* ask("set_approval_rules", { rules: [{ tool: "Bash", decision: "ask" }], reason: "Guard shell" }, false)).result), "denied")
      const approvedRules = ok((yield* ask("set_approval_rules", { rules: [{ tool: "Bash", decision: "ask" }], expiry_minutes: 45 }, true)).result)
      deep(pick(approvedRules, "rules", "expiry_minutes"), [[{ tool: "Bash", decision: "ask" }], 45])
    }),
  )

  tSettings(
    "lists, archives and updates extended project settings, skills, and MCP servers",
    Effect.fnUntraced(function* ({ p, proj: kiw, me, s }) {
      const patch = {
        output_style: "concise",
        pull_requests: false,
        watch_pull_requests: "failures",
        pr_preview_url: "https://preview.example.com/{pr}",
        merge_approval: true,
        require_pr_approval: true,
        done_when_merged: false,
      } as const
      const updated = yield* s.ok("update_project", { project_id: kiw.key, ...patch })
      for (const [k, v] of Object.entries(patch)) eq(updated[k], v, k)

      eq((yield* s.ok("update_project", { project_id: kiw.key, archived: true }))["archived"], true)
      deep([(yield* s.list("list_projects", {})).length, (yield* s.list("list_projects", { include_archived: true })).length], [0, 1])
      eq((yield* s.ok("update_project", { project_id: kiw.key, archived: false }))["archived"], false)
      const ask = (tool: string, args: unknown, allow: boolean) => settingsAsked(me, tool, args, allow)
      inc(err((yield* ask("update_project", { project_id: kiw.key, github_account: "octo", reason: "Use octo" }, false)).result), "didn't approve")
      eq(ok((yield* ask("update_project", { project_id: kiw.key, github_account: "octo", reason: "Use octo" }, true)).result)["github_account"], "octo")

      const skillId = str(yield* s.ok("add_skill", { content: skillDoc("my-skill", "First body") }), "id")
      eq((yield* s.ok("update_skill", { id: skillId, content: skillDoc("my-skill", "Second body"), enabled: false }))["enabled"], false)
      eq((yield* s.ok("set_agent_tool_switch", { scope: "project", scope_id: kiw.key, item_id: skillId, enabled: false }))["ok"], true)
      deep((yield* s.ok("update_project_agent_tools", { project_id: kiw.key, disabled_skills: [skillId] }))["disabled_skills"], [skillId])
      const globalSkills = (yield* s.ok("get_agent_tools", {}))["skills"]
      assert.isTrue(Array.isArray(globalSkills) && globalSkills.some((x) => at(x, "id") === skillId))
      deep((yield* s.ok("get_agent_tools", { project_id: kiw.key }))["disabled_skills"], [skillId])
      deep([(yield* s.ok("remove_skill", { id: skillId }))["ok"], yield* pendingApprovals], [true, 0])

      const addArgs = { name: "sentry", config: { type: "http", url: "https://mcp.sentry.dev" }, enabled: false, reason: "Error tracking" }
      inc(err((yield* ask("add_mcp_server", addArgs, false)).result), "denied")
      const addedServer = ok((yield* ask("add_mcp_server", addArgs, true)).result)
      const serverId = str(addedServer, "id")
      eq(addedServer["name"], "sentry")

      const switchArgs = { scope: "profile", scope_id: p.name, item_id: serverId, enabled: true, reason: "Enable sentry" }
      inc(err((yield* ask("set_agent_tool_switch", switchArgs, false)).result), "denied")
      eq(ok((yield* ask("set_agent_tool_switch", switchArgs, true)).result)["ok"], true)
      eq(ok((yield* ask("update_mcp_server", { id: serverId, auto_allow: true, reason: "Pre-approve sentry" }, true)).result)["auto_allow"], true)
      eq(ok((yield* ask("remove_mcp_server", { id: serverId, reason: "No longer needed" }, true)).result)["ok"], true)
    }),
  )
})
