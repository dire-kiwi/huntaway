import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Result } from "effect"
import type { Agent } from "@huntaway/contracts"
import { RunId, Timestamp } from "@huntaway/contracts"
import { gitRepo, TestBoard, TestMcp, TestMcpOver, TestTools } from "@huntaway/testing"
import { AcpModelsScript } from "../../agents/AcpQueries.ts"
import { CodexModelsScript } from "../../agents/CodexQueries.ts"
import { AgentConfigs } from "../../profiles/AgentConfigs.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { Projects } from "../../projects/Projects.ts"
import { LaunchFacts } from "../../runs/LaunchFacts.ts"
import { RunRepo } from "../../runs/RunRepo.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { agentOf, agentOn, bound, deep, eq, idOf, inc, pick, profile, project, setTask } from "./tests/board.ts"

const AT = Timestamp.make("2026-12-14T08:00:00.000Z")
const TestMcpWithExe = () => TestMcpOver().pipe(Layer.provideMerge(TestTools.layer), Layer.provideMerge(TestBoard({ exe: "/bin/huntaway" })))

const codexModel = (id: string, is_default = false, efforts: ReadonlyArray<string> = ["low", "medium", "high"], default_effort: string | null = "medium") => ({
  id,
  name: id,
  description: "",
  is_default,
  efforts,
  default_effort,
})

const acpModel = (id: string, is_default = false) => ({
  id,
  name: id,
  description: null,
  is_default,
  efforts: [],
  default_effort: null,
})

const makeConfig = (name: string, agent: Agent, extra: { readonly api_url?: string | null; readonly command?: string | null } = {}) =>
  Effect.flatMap(AgentConfigs, (configs) =>
    configs.create({
      name,
      config_dir: `/tmp/cfg-${name.toLowerCase().replace(/\s+/g, "-")}`,
      agent,
      ...extra,
    }),
  ).pipe(Effect.orDie)

const makeRun = (task_id: ReturnType<typeof idOf>) =>
  Effect.flatMap(RunRepo, (runs) => runs.insert({ id: RunId.make(`run-${task_id}`), task_id, kind: "prompt", created_at: AT }))

describe("task model and agent config selection (HE-174)", () => {
  it.effect("create_task picks a matching Codex config for Codex models and aliases, preferring the caller's config", () =>
    Effect.gen(function* () {
      const claude = yield* makeConfig("Claude Personal", "claude")
      const codexA = yield* makeConfig("Codex A", "codex")
      const codexB = yield* makeConfig("Codex B", "codex")
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [claude.id, codexA.id, codexB.id] }).pipe(Effect.orDie)
      const tmt = yield* project(p, "tmtasengine", "TMT")
      yield* (yield* CodexModelsScript).set([
        codexModel("gpt-6-astra"),
        codexModel("gpt-6.3-astra", false, ["low", "medium", "high"], "medium"),
        codexModel("gpt-6.1-sol", true),
      ])

      const tasks = yield* Tasks
      const tmt1 = yield* tasks.create({ project_id: tmt.id, title: "TMT-1", claude_config_id: codexB.id, model: "gpt-6.3-astra" }, { _tag: "User" })
      const fromTmt1 = bound(yield* agentOn(tmt1))
      const fromAssistant = bound(yield* agentOf(p))

      // Exact TMT-1 reproduction: Codex task creates a child with model "gpt-6.3-astra" while project default is Claude.
      const tmt2 = yield* fromTmt1.ok("create_task", { title: "Archive worker", model: "gpt-6.3-astra", effort: "medium", start: false })
      deep(pick(tmt2, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codexB.id])
      const row2 = yield* tasks.get(idOf(tmt2))
      deep([row2.claude_config_id, row2.model, row2.effort], [codexB.id, "gpt-6.3-astra", "medium"])

      // LaunchFacts launches Codex (not Claude!) with gpt-6.3-astra.
      const launched = yield* (yield* LaunchFacts).launch(yield* makeRun(row2.id), "Start working on this task.")
      deep([launched.runStart?.runtime, launched.runStart?.model, launched.runStart?.effort], ["codex", "gpt-6.3-astra", "medium"])

      // Short alias "astra" (case-insensitive) resolves to the latest versioned gpt-*-astra model and picks Codex.
      const tmt3 = yield* fromAssistant.ok("create_task", { project_id: "TMT", title: "On Astra alias", model: "ASTRA", start: false })
      deep(pick(tmt3, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codexA.id])

      // Omitting model still uses the project/profile default config (Claude).
      const tmt4 = yield* fromTmt1.ok("create_task", { title: "Default config", start: false })
      deep(pick(tmt4, "agent", "claude_config_id"), ["claude", claude.id])
      assert.isUndefined(tmt4["model"])

      // Scratch task without project_id resolves against the profile's configs.
      const scratch = yield* fromAssistant.ok("create_task", { type: "scratch", title: "Scratch Astra", model: "astra", start: false })
      deep(pick(scratch, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codexA.id])

      // get_project lists available agent_configs with default marker.
      const proj = yield* fromTmt1.ok("get_project", {})
      deep(proj["agent_configs"], [
        { id: claude.id, name: "Claude Personal", agent: "claude", default: true },
        { id: codexA.id, name: "Codex A", agent: "codex", default: false },
        { id: codexB.id, name: "Codex B", agent: "codex", default: false },
      ])
    }).pipe(Effect.scoped, Effect.provide(TestMcpWithExe())),
  )

  it.effect("supports explicit claude_config_id (id, name, or harness), Claude on Codex-default projects, and ACP models", () =>
    Effect.gen(function* () {
      const codex = yield* makeConfig("Codex Main", "codex")
      const claude = yield* makeConfig("Claude Main", "claude")
      const agy = yield* makeConfig("Antigravity", "acp", { command: "agy acp" })
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [codex.id, claude.id, agy.id] }).pipe(Effect.orDie)
      yield* project(p, "web", "WEB")
      yield* (yield* CodexModelsScript).set([codexModel("gpt-6.3-astra", true)])
      yield* (yield* AcpModelsScript).set(Result.succeed([acpModel("gemini-3-pro", true), acpModel("claude-sonnet-4-6")]))
      const m = bound(yield* agentOf(p))

      // Claude model when project default is Codex -> switches to Claude config.
      const onOpus = yield* m.ok("create_task", { project_id: "WEB", title: "Opus task", model: "opus", start: false })
      deep(pick(onOpus, "model", "agent", "claude_config_id"), ["opus", "claude", claude.id])

      // ACP model -> switches to ACP config.
      const onAcp = yield* m.ok("create_task", { project_id: "WEB", title: "Gemini task", model: "gemini-3-pro", start: false })
      deep(pick(onAcp, "model", "agent", "claude_config_id"), ["gemini-3-pro", "acp", agy.id])

      // Explicit config by harness, name, or id (with and without model).
      const byHarness = yield* m.ok("create_task", { project_id: "WEB", title: "Default Claude", claude_config_id: "claude", start: false })
      deep(pick(byHarness, "agent", "claude_config_id"), ["claude", claude.id])
      const byName = yield* m.ok("create_task", {
        project_id: "WEB",
        title: "By Name",
        claude_config_id: "antigravity",
        model: "claude-sonnet-4-6",
        start: false,
      })
      deep(pick(byName, "model", "agent", "claude_config_id"), ["claude-sonnet-4-6", "acp", agy.id])
      const byId = yield* m.ok("create_task", { project_id: "WEB", title: "By ID", claude_config_id: codex.id, model: "astra", start: false })
      deep(pick(byId, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codex.id])

      // Mismatched explicit config + model and unknown config fail cleanly without creating tasks.
      inc(
        yield* m.err("create_task", { project_id: "WEB", title: "Mismatch 1", claude_config_id: "claude", model: "gpt-6.3-astra", start: false }),
        "Codex model",
      )
      inc(yield* m.err("create_task", { project_id: "WEB", title: "Mismatch 2", claude_config_id: "codex", model: "opus", start: false }), "Claude model")
      inc(yield* m.err("create_task", { project_id: "WEB", title: "Bad cfg", claude_config_id: "nope", start: false }), "unknown agent config")
      const all = yield* (yield* Tasks).list({ _tag: "ByProfile", profile_id: p.id })
      eq(all.filter((t) => t.title.startsWith("Mismatch") || t.title === "Bad cfg").length, 0)
    }).pipe(Effect.scoped, Effect.provide(TestMcp())),
  )

  it.effect("rejects Codex models when no Codex config is available, unless Claude uses a custom API proxy", () =>
    Effect.gen(function* () {
      const claude = yield* makeConfig("Claude Only", "claude")
      const proxy = yield* makeConfig("Proxy Claude", "claude", { api_url: "https://proxy.example/v1" })
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [claude.id] }).pipe(Effect.orDie)
      const proj = yield* project(p, "web", "WEB")
      const m = bound(yield* agentOf(p))

      inc(yield* m.err("create_task", { project_id: "WEB", title: "No Codex 1", model: "gpt-6.3-astra", start: false }), "no Codex config")
      inc(yield* m.err("create_task", { project_id: "WEB", title: "No Codex 2", model: "astra", start: false }), "no Codex config")
      eq((yield* (yield* Tasks).list({ _tag: "ByProject", project_id: proj.id })).length, 0)

      // Custom API proxy on Claude allows non-Claude model ids like gpt-6.3-astra.
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [proxy.id] }).pipe(Effect.orDie)
      const onProxy = yield* m.ok("create_task", { project_id: "WEB", title: "Via Proxy", model: "gpt-6.3-astra", start: false })
      deep(pick(onProxy, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "claude", proxy.id])
    }).pipe(Effect.scoped, Effect.provide(TestMcp())),
  )

  it.effect("update_task switches config before start, clears incompatible models, and enforces started-session rules", () =>
    Effect.gen(function* () {
      const claude = yield* makeConfig("Claude", "claude")
      const codex = yield* makeConfig("Codex", "codex")
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [claude.id, codex.id] }).pipe(Effect.orDie)
      yield* project(p, "web", "WEB")
      yield* (yield* CodexModelsScript).set([codexModel("gpt-6.1-sol"), codexModel("gpt-6.3-astra")])
      const m = bound(yield* agentOf(p))
      const tasks = yield* Tasks

      // Unstarted Claude task updated with model "astra" switches to Codex + gpt-6.3-astra.
      const t = yield* m.ok("create_task", { project_id: "WEB", title: "Switchable", model: "opus", start: false })
      deep(pick(t, "model", "agent", "claude_config_id"), ["opus", "claude", claude.id])
      const toAstra = yield* m.ok("update_task", { task_id: t["key"], model: "astra" })
      deep(pick(toAstra, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codex.id])

      // Explicit config switch back to Claude without model clears incompatible Codex model.
      const toClaude = yield* m.ok("update_task", { task_id: t["key"], claude_config_id: "claude" })
      deep(pick(toClaude, "agent", "claude_config_id"), ["claude", claude.id])
      assert.isUndefined(toClaude["model"])
      eq((yield* tasks.get(idOf(t))).model, null)

      // Reset via empty claude_config_id on an unstarted Codex task returns to default (Claude).
      yield* m.ok("update_task", { task_id: t["key"], claude_config_id: "codex", model: "gpt-6.3-astra" })
      const reset = yield* m.ok("update_task", { task_id: t["key"], claude_config_id: "" })
      deep(pick(reset, "agent", "claude_config_id"), ["claude", claude.id])
      eq((yield* tasks.get(idOf(t))).model, null)

      // Once started on Claude, switching to a Codex model or config fails.
      yield* setTask(idOf(t), { session_id: "sess-claude" })
      inc(yield* m.err("update_task", { task_id: t["key"], model: "astra" }), "already started on claude")
      inc(yield* m.err("update_task", { task_id: t["key"], claude_config_id: "codex" }), "already started")

      // Once started on Codex, resolving a Codex alias updates model without touching claude_config_id; Claude model fails.
      const c = yield* m.ok("create_task", { project_id: "WEB", title: "Started Codex", model: "gpt-6.1-sol", start: false })
      yield* setTask(idOf(c), { session_id: "sess-codex" })
      const updatedCodex = yield* m.ok("update_task", { task_id: c["key"], model: "astra" })
      deep(pick(updatedCodex, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codex.id])
      inc(yield* m.err("update_task", { task_id: c["key"], model: "opus" }), "already started on codex")
    }).pipe(Effect.scoped, Effect.provide(TestMcp())),
  )

  it.effect("also_in task sets propagate resolved claude_config_id to follower tasks, and LaunchFacts resolves Codex aliases", () =>
    Effect.gen(function* () {
      const claude = yield* makeConfig("Claude", "claude")
      const codex = yield* makeConfig("Codex", "codex")
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [claude.id, codex.id] }).pipe(Effect.orDie)
      const projects = yield* Projects
      const api = yield* projects.create({ profile_id: p.id, name: "api", key: "API", repo_path: yield* gitRepo }).pipe(Effect.orDie)
      const web = yield* projects.create({ profile_id: p.id, name: "web", key: "WEB", repo_path: yield* gitRepo }).pipe(Effect.orDie)
      yield* (yield* CodexModelsScript).set([codexModel("gpt-6.3-astra", false, ["low", "medium"], "medium")])
      const m = bound(yield* agentOf(p))
      const tasks = yield* Tasks

      const lead = yield* m.ok("create_task", { title: "Cross-repo Astra", project_id: api.key, also_in: [web.key], model: "astra", start: false })
      const follower = yield* m.ok("get_task", { task_id: "WEB-1" })
      deep(pick(lead, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codex.id])
      deep(pick(follower, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codex.id])

      // Direct DB/project alias fallback in LaunchFacts: Codex resolves "astra" and clamps effort; Claude skips Codex project defaults.
      yield* projects.update(api.id, { model: "astra" }).pipe(Effect.orDie)
      const codexDefault = yield* tasks.create(
        { project_id: api.id, title: "Codex alias default", claude_config_id: codex.id, effort: "high" },
        { _tag: "User" },
      )
      const codexPrepared = yield* (yield* LaunchFacts).launch(yield* makeRun(codexDefault.id), "go")
      deep([codexPrepared.runStart?.runtime, codexPrepared.runStart?.model, codexPrepared.runStart?.effort], ["codex", "gpt-6.3-astra", "medium"])

      const claudeDefault = yield* tasks.create({ project_id: api.id, title: "Claude ignores codex default", claude_config_id: claude.id }, { _tag: "User" })
      const claudePrepared = yield* (yield* LaunchFacts).launch(yield* makeRun(claudeDefault.id), "go")
      deep([claudePrepared.runStart?.runtime, claudePrepared.runStart?.model], ["claude", ""])
    }).pipe(Effect.scoped, Effect.provide(TestMcpWithExe())),
  )

  it.effect("reports a helpful error when a Codex alias has no matching model", () =>
    Effect.gen(function* () {
      const codex = yield* makeConfig("Codex", "codex")
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [codex.id] }).pipe(Effect.orDie)
      yield* project(p, "web", "WEB")
      yield* (yield* CodexModelsScript).set([codexModel("gpt-6.1-sol")])
      const m = bound(yield* agentOf(p))

      const errMsg = yield* m.err("create_task", { project_id: "WEB", title: "Missing alias", model: "astra", start: false })
      inc(errMsg, 'no Codex model matches "astra"')
      inc(errMsg, "gpt-6.1-sol")
    }).pipe(Effect.scoped, Effect.provide(TestMcp())),
  )

  it.effect("also_in sets handle follower projects with their own claude_config_ids", () =>
    Effect.gen(function* () {
      const claudeA = yield* makeConfig("Claude A", "claude")
      const codexA = yield* makeConfig("Codex A", "codex")
      const claudeB = yield* makeConfig("Claude B", "claude")
      const codexB = yield* makeConfig("Codex B", "codex")
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [claudeA.id, codexA.id] }).pipe(Effect.orDie)
      const projects = yield* Projects
      const api = yield* projects.create({ profile_id: p.id, name: "api", key: "API", repo_path: yield* gitRepo }).pipe(Effect.orDie)
      const web = yield* projects.create({ profile_id: p.id, name: "web", key: "WEB", repo_path: yield* gitRepo }).pipe(Effect.orDie)
      yield* projects.update(web.id, { claude_config_ids: [claudeB.id] }).pipe(Effect.orDie)
      yield* (yield* CodexModelsScript).set([codexModel("gpt-6.3-astra")])
      const m = bound(yield* agentOf(p))
      const tasks = yield* Tasks

      // Follower has its own Claude config (Claude B): same-agent match keeps model "opus".
      const leadOpus = yield* m.ok("create_task", { title: "Opus set", project_id: api.key, also_in: [web.key], model: "opus", start: false })
      const followerOpus = yield* m.ok("get_task", { task_id: "WEB-1" })
      deep(pick(leadOpus, "model", "claude_config_id"), ["opus", claudeA.id])
      deep(pick(followerOpus, "model", "claude_config_id"), ["opus", claudeB.id])

      // Direct Tasks.create with explicit claude_config_id (as the web UI sends) also succeeds.
      const direct = yield* tasks.create({ project_id: api.id, also_in: [web.key], title: "Direct UI set", claude_config_id: claudeA.id }, { _tag: "User" })
      const directFollower = yield* m.ok("get_task", { task_id: "WEB-2" })
      eq(direct.claude_config_id, claudeA.id)
      eq(directFollower["claude_config_id"], claudeB.id)

      // Follower has only Claude B while lead runs Codex Astra: follower falls back to Claude B and drops the Codex model.
      const leadAstra = yield* m.ok("create_task", { title: "Astra set", project_id: api.key, also_in: [web.key], model: "astra", start: false })
      const followerFallback = yield* m.ok("get_task", { task_id: "WEB-3" })
      deep(pick(leadAstra, "model", "agent", "claude_config_id"), ["gpt-6.3-astra", "codex", codexA.id])
      deep(pick(followerFallback, "agent", "claude_config_id"), ["claude", claudeB.id])
      assert.isUndefined(followerFallback["model"])

      // Once follower also has Codex B, follower picks Codex B and keeps gpt-6.3-astra.
      yield* projects.update(web.id, { claude_config_ids: [claudeB.id, codexB.id] }).pipe(Effect.orDie)
      const leadAstra2 = yield* m.ok("create_task", { title: "Astra set 2", project_id: api.key, also_in: [web.key], model: "astra", start: false })
      const followerCodexB = yield* m.ok("get_task", { task_id: "WEB-4" })
      deep(pick(leadAstra2, "model", "claude_config_id"), ["gpt-6.3-astra", codexA.id])
      deep(pick(followerCodexB, "model", "claude_config_id"), ["gpt-6.3-astra", codexB.id])
    }).pipe(Effect.scoped, Effect.provide(TestMcp())),
  )

  it.effect("also_in sets without a requested config or model keep each follower project's own default config", () =>
    Effect.gen(function* () {
      const claudeA = yield* makeConfig("Claude A", "claude")
      const claudeB = yield* makeConfig("Claude B", "claude")
      const codexX = yield* makeConfig("Codex X", "codex")
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [claudeA.id] }).pipe(Effect.orDie)
      const projects = yield* Projects
      const api = yield* projects.create({ profile_id: p.id, name: "api", key: "API", repo_path: yield* gitRepo }).pipe(Effect.orDie)
      const web = yield* projects.create({ profile_id: p.id, name: "web", key: "WEB", repo_path: yield* gitRepo }).pipe(Effect.orDie)
      const m = bound(yield* agentOf(p))
      const tasks = yield* Tasks

      // Follower's list includes the lead's config (Claude A) after its own default (Codex X).
      yield* projects.update(web.id, { claude_config_ids: [codexX.id, claudeA.id] }).pipe(Effect.orDie)
      const lead1 = yield* m.ok("create_task", { title: "Default set 1", project_id: api.key, also_in: [web.key], start: false })
      const fol1 = yield* m.ok("get_task", { task_id: "WEB-1" })
      eq(lead1["claude_config_id"], claudeA.id)
      deep(pick(fol1, "agent", "claude_config_id"), ["codex", codexX.id])

      // Follower's list has a different Claude config (Claude B) after its own default (Codex X), without lead's config.
      yield* projects.update(web.id, { claude_config_ids: [codexX.id, claudeB.id] }).pipe(Effect.orDie)
      const lead2 = yield* tasks.create({ project_id: api.id, also_in: [web.key], title: "Default set 2" }, { _tag: "User" })
      const fol2 = yield* m.ok("get_task", { task_id: "WEB-2" })
      eq(lead2.claude_config_id, claudeA.id)
      deep(pick(fol2, "agent", "claude_config_id"), ["codex", codexX.id])

      // Follower's list has [Claude B, Claude A]: follower keeps its own default login (Claude B), not lead's Claude A.
      yield* projects.update(web.id, { claude_config_ids: [claudeB.id, claudeA.id] }).pipe(Effect.orDie)
      const lead3 = yield* m.ok("create_task", { title: "Default set 3", project_id: api.key, also_in: [web.key], start: false })
      const fol3 = yield* m.ok("get_task", { task_id: "WEB-3" })
      eq(lead3["claude_config_id"], claudeA.id)
      eq(fol3["claude_config_id"], claudeB.id)

      // Unrecognised model id (e.g. Bedrock id) with no explicit config: both lead and follower keep the model.
      yield* projects.update(web.id, { claude_config_ids: null }).pipe(Effect.orDie)
      const bedrock = "us.anthropic.claude-opus-5-5-v1:0"
      const lead4 = yield* tasks.create({ project_id: api.id, also_in: [web.key], title: "Bedrock set", model: bedrock }, { _tag: "User" })
      const fol4 = yield* m.ok("get_task", { task_id: "WEB-4" })
      deep([lead4.claude_config_id, lead4.model], [claudeA.id, bedrock])
      deep(pick(fol4, "claude_config_id", "model"), [claudeA.id, bedrock])

      const lead5 = yield* m.ok("create_task", { title: "Bedrock MCP set", project_id: api.key, also_in: [web.key], model: bedrock, start: false })
      const fol5 = yield* m.ok("get_task", { task_id: "WEB-5" })
      deep(pick(lead5, "claude_config_id", "model"), [claudeA.id, bedrock])
      deep(pick(fol5, "claude_config_id", "model"), [claudeA.id, bedrock])
    }).pipe(Effect.scoped, Effect.provide(TestMcp())),
  )

  it.effect("update_task with claude_config_id='' and a model resets to default config instead of keeping the old one", () =>
    Effect.gen(function* () {
      const codexA = yield* makeConfig("Codex A", "codex")
      const codexB = yield* makeConfig("Codex B", "codex")
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [codexA.id, codexB.id] }).pipe(Effect.orDie)
      yield* project(p, "web", "WEB")
      yield* (yield* CodexModelsScript).set([codexModel("gpt-6.1-sol"), codexModel("gpt-6.3-astra")])
      const m = bound(yield* agentOf(p))

      const t = yield* m.ok("create_task", { project_id: "WEB", title: "On B", claude_config_id: codexB.id, model: "gpt-6.1-sol", start: false })
      eq(t["claude_config_id"], codexB.id)

      // Reset to default with an explicit Codex model moves from Codex B back to Codex A.
      const resetCodex = yield* m.ok("update_task", { task_id: t["key"], claude_config_id: "", model: "gpt-6.3-astra" })
      deep(pick(resetCodex, "claude_config_id", "model"), [codexA.id, "gpt-6.3-astra"])

      // Reset to default with a custom model (final fallback branch) also resets from Codex B to Codex A.
      yield* m.ok("update_task", { task_id: t["key"], claude_config_id: codexB.id })
      const resetCustom = yield* m.ok("update_task", { task_id: t["key"], claude_config_id: "", model: "custom-model" })
      deep(pick(resetCustom, "claude_config_id", "model"), [codexA.id, "custom-model"])
    }).pipe(Effect.scoped, Effect.provide(TestMcp())),
  )

  it.effect("switching an unstarted task's config clears kept models the new agent can't run (including ACP models)", () =>
    Effect.gen(function* () {
      const claude = yield* makeConfig("Claude", "claude")
      const proxy = yield* makeConfig("Proxy Claude", "claude", { api_url: "https://proxy.example/v1" })
      const codex = yield* makeConfig("Codex", "codex")
      const agy = yield* makeConfig("Antigravity", "acp", { command: "agy acp" })
      const p = yield* profile("personal")
      yield* (yield* Profiles).update(p.id, { claude_config_ids: [claude.id, proxy.id, codex.id, agy.id] }).pipe(Effect.orDie)
      yield* project(p, "web", "WEB")
      yield* (yield* CodexModelsScript).set([codexModel("gpt-6.3-astra")])
      yield* (yield* AcpModelsScript).set(Result.succeed([acpModel("gemini-3-pro", true), acpModel("claude-sonnet-4-6")]))
      const m = bound(yield* agentOf(p))
      const tasks = yield* Tasks

      // ACP task with gemini-3-pro -> switching to Claude clears gemini-3-pro.
      const t1 = yield* m.ok("create_task", { project_id: "WEB", title: "ACP to Claude", model: "gemini-3-pro", start: false })
      deep(pick(t1, "agent", "model"), ["acp", "gemini-3-pro"])
      const toClaude = yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "claude" })
      deep(pick(toClaude, "agent", "claude_config_id"), ["claude", claude.id])
      eq((yield* tasks.get(idOf(t1))).model, null)

      // ACP task with gemini-3-pro -> resetting to default (Claude) also clears gemini-3-pro.
      yield* m.ok("update_task", { task_id: t1["key"], model: "gemini-3-pro" })
      const resetDefault = yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "" })
      deep(pick(resetDefault, "agent", "claude_config_id"), ["claude", claude.id])
      eq((yield* tasks.get(idOf(t1))).model, null)

      // ACP task with gemini-3-pro -> switching to Codex clears gemini-3-pro.
      yield* m.ok("update_task", { task_id: t1["key"], model: "gemini-3-pro" })
      const toCodex = yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "codex" })
      deep(pick(toCodex, "agent", "claude_config_id"), ["codex", codex.id])
      eq((yield* tasks.get(idOf(t1))).model, null)

      // ACP task with gemini-3-pro -> switching to custom-API Proxy Claude keeps gemini-3-pro.
      yield* m.ok("update_task", { task_id: t1["key"], model: "gemini-3-pro" })
      const toProxy = yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "Proxy Claude" })
      deep(pick(toProxy, "agent", "claude_config_id", "model"), ["claude", proxy.id, "gemini-3-pro"])

      // ACP task with claude-sonnet-4-6 -> switching to standard Claude keeps claude-sonnet-4-6.
      yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "acp", model: "claude-sonnet-4-6" })
      const keepClaudeModel = yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "Claude" })
      deep(pick(keepClaudeModel, "claude_config_id", "model"), [claude.id, "claude-sonnet-4-6"])

      // Claude task with claude-sonnet-4-6 -> switching to ACP (which offers it) keeps it; opus (not offered) is cleared.
      const keepAcpModel = yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "acp" })
      deep(pick(keepAcpModel, "claude_config_id", "model"), [agy.id, "claude-sonnet-4-6"])
      yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "Claude", model: "opus" })
      const dropOpus = yield* m.ok("update_task", { task_id: t1["key"], claude_config_id: "acp" })
      deep(pick(dropOpus, "claude_config_id"), [agy.id])
      eq((yield* tasks.get(idOf(t1))).model, null)
    }).pipe(Effect.scoped, Effect.provide(TestMcp())),
  )
})
