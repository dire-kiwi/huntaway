import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem } from "effect"
import { SqlClient } from "effect/sql"
import type { ProfileId, ProjectId as ProjectIdT, TaskId } from "@huntaway/contracts"
import { ProjectId } from "@huntaway/contracts"
import { tempDir, TestBoard } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { AgentTools } from "./AgentTools.ts"
import { AgentToolsRepo } from "./AgentToolsRepo.ts"
import { builtinId, checkoutDir } from "./BuiltinSkills.ts"
import { toolPrefix } from "./claude/access.ts"
import { errorTag, insertTask, skillMd } from "./tests/helpers.ts"

const run = <A, E, R>(effect: Effect.Effect<A, E, R>, opts?: Parameters<typeof TestBoard>[0]) => effect.pipe(Effect.scoped, Effect.provide(TestBoard(opts)))
const md = (name: string, desc = "d") => skillMd(name, desc)
const board = (name = "p") =>
  Effect.gen(function* () {
    const profile = (yield* (yield* Profiles).create({ name })).id
    const project = (yield* (yield* Projects).create({
      profile_id: profile,
      name: `${name}-a`,
      key: name.toUpperCase().slice(0, 3),
      repo_path: `${yield* tempDir}/a`,
    })).id
    return { profile, project }
  })
const written = (dir: string | null) =>
  dir === null
    ? Effect.succeed([])
    : Effect.flatMap(FileSystem.FileSystem, (fs) =>
        fs.readDirectory(`${dir}/.claude/skills`).pipe(
          Effect.map((ns) => ns.toSorted()),
          Effect.orElseSucceed(() => []),
        ),
      )
const menuOf = (task: TaskId) => Effect.flatMap(AgentTools, (t) => Effect.map(t.taskSkills(task), (r) => r.skills.map((s) => s.name)))
const failAs = <A, E extends { readonly _tag: string }, R>(eff: Effect.Effect<A, E, R>, want: string) =>
  Effect.map(errorTag(eff), (got) => assert.strictEqual(got, want))
const sw = (scope: "profile" | "project", scope_id: ProfileId | ProjectIdT, item_id: string, enabled: boolean | null) =>
  Effect.flatMap(AgentTools, (t) => t.setSwitch({ scope, scope_id, item_id, enabled }))
const addS = (p: ProjectIdT | null, name: string, desc = "d") => Effect.flatMap(AgentTools, (t) => t.addSkill(p, { content: md(name, desc) }))
const delTask = (id: TaskId) => Effect.flatMap(TaskDeletion, (d) => d.delete(id, { deleteBranch: false }, Actor.user))

describe("AgentTools", () => {
  it.effect("resolves profile/project switches, own overrides, validation, servers, and workflow overrides", () =>
    run(
      Effect.gen(function* () {
        const tools = yield* AgentTools
        const tasks = yield* Tasks
        const repo = yield* AgentToolsRepo
        const fs = yield* FileSystem.FileSystem
        const sql = yield* SqlClient.SqlClient
        const { profile, project } = yield* board()
        const other = (yield* (yield* Projects).create({ profile_id: profile, name: "b", key: "B", repo_path: `${yield* tempDir}/b` })).id

        const [on, off] = [yield* addS(null, "on"), yield* addS(null, "off")]
        yield* addS(project, "own")
        yield* sw("profile", profile, on.id, true)
        yield* sw("project", other, on.id, false)
        yield* sw("project", other, off.id, true)
        const [a, b] = [
          yield* tasks.create({ project_id: project, title: "A" }, Actor.user),
          yield* tasks.create({ project_id: other, title: "B" }, Actor.user),
        ]
        const runA = yield* tools.forRun(a)
        assert.deepStrictEqual([yield* written(runA.skills_dir), yield* written((yield* tools.forRun(b)).skills_dir)], [["on", "own"], ["off"]])

        const mine = yield* addS(project, "on", "mine")
        yield* tools.forRun(a)
        assert.strictEqual(yield* fs.readFileString(`${runA.skills_dir}/.claude/skills/on/SKILL.md`), md("on", "mine"))
        yield* tools.updateSkill(project, mine.id, { enabled: false })
        yield* tools.forRun(a)
        assert.strictEqual(yield* fs.readFileString(`${runA.skills_dir}/.claude/skills/on/SKILL.md`), md("on"))

        yield* sw("project", other, on.id, null)
        assert.deepStrictEqual(yield* written((yield* tools.forRun(b)).skills_dir), ["off", "on"])
        yield* tools.removeSkill(null, off.id)
        assert.isUndefined((yield* repo.switches("project", other))[off.id])
        const view = yield* tools.project(other)
        assert.deepStrictEqual(
          [view.profile_switches, view.global_skills.map((s) => s.name), (yield* tools.global).profile_switches[profile]],
          [{ [on.id]: true }, ["on"], { [on.id]: true }],
        )
        yield* failAs(tools.setSwitch({ scope: "profile", scope_id: profile, item_id: "missing", enabled: true }), "ToolNotFound")
        yield* failAs(tools.setSwitch({ scope: "profile", scope_id: "nobody", item_id: on.id, enabled: true }), "ToolNotFound")
        yield* failAs(tools.setSwitch({ scope: "profile", scope_id: profile, enabled: true }), "ToolInvalid")

        yield* addS(project, "x")
        yield* failAs(addS(project, "x"), "ToolConflict")
        yield* addS(null, "x")
        yield* failAs(tools.addSkill(null, { content: "# no" }), "ToolInvalid")
        const server = yield* tools.addServer(project, { name: " search ", config: { url: "https://s" }, auto_allow: true })
        assert.deepStrictEqual([server.name, server.config.type], ["search", "http"])
        yield* failAs(tools.addServer(project, { name: "search", config: { url: "https://s" } }), "ToolConflict")
        yield* failAs(tools.addServer(project, { name: "huntaway", config: { url: "https://s" } }), "ToolInvalid")
        yield* failAs(tools.addServer(project, { name: "y", config: { type: "stdio" } }), "ToolInvalid")
        const updated = yield* tools.updateServer(project, server.id, { enabled: false })
        assert.deepStrictEqual([updated.enabled, updated.auto_allow], [false, true])
        yield* failAs(tools.updateServer(null, server.id, { enabled: false }), "ToolNotFound")
        assert.deepStrictEqual(
          (yield* tools.updateProject(project, { disabled_skills: [" pdf ", "pdf", "plug:x"], disabled_mcp_servers: ["claude.ai Gmail"] })).disabled_skills,
          ["pdf", "plug:x"],
        )
        yield* failAs(tools.updateProject(project, { disabled_skills: ["two words"] }), "ToolInvalid")
        yield* failAs(tools.updateProject(project, { disabled_mcp_servers: ["huntaway"] }), "ToolInvalid")
        yield* failAs(tools.project(ProjectId.make("missing")), "ToolNotFound")
        yield* tools.removeServer(project, server.id)
        yield* failAs(tools.removeServer(project, server.id), "ToolNotFound")

        yield* tools.addServer(project, { name: "docs", config: { url: "https://d" } })
        yield* tools.addServer(project, { name: "search", config: { command: "s" }, auto_allow: true })
        yield* sw("profile", profile, (yield* tools.addServer(null, { name: "google", config: { command: "uvx" } })).id, true)
        yield* tools.updateProject(project, { disabled_skills: ["pdf"], disabled_mcp_servers: ["claude.ai Gmail"] })
        yield* sql`UPDATE project_agent_tools SET disabled_skills = '["pdf","two words"]' WHERE project_id = ${project}`
        const baseRun = yield* tools.forRun(a)
        assert.deepStrictEqual(
          [Object.keys(baseRun.mcp_servers), baseRun.allowed, baseRun.disallowed],
          [["docs", "search"], [toolPrefix("search")], ["Skill(pdf)", "mcp__claude_ai_Gmail"]],
        )
        const step = yield* insertTask({ profile_id: profile, project_id: project, kind: "review", task_type: "workflow", parent_id: a.id, title: "step" })
        yield* sql`INSERT INTO thread_tools (task_id, disabled_mcp_servers) VALUES (${step.id}, '["docs"]')`
        const stepRun = yield* tools.forRun(step)
        assert.deepStrictEqual([Object.keys(stepRun.mcp_servers), stepRun.disallowed.includes("mcp__docs")], [["search"], true])
        assert.deepStrictEqual(Object.keys((yield* tools.forRun(a)).mcp_servers), ["docs", "search"])
      }),
    ),
  )

  it.effect("scopes assistant/routine global tools, drops stale board skills from `/` menu, and isolates review threads", () =>
    run(
      Effect.gen(function* () {
        const tools = yield* AgentTools
        const tasks = yield* Tasks
        const repo = yield* AgentToolsRepo
        const fs = yield* FileSystem.FileSystem
        const sql = yield* SqlClient.SqlClient
        const [me, other] = [(yield* (yield* Profiles).create({ name: "me" })).id, (yield* (yield* Profiles).create({ name: "other" })).id]
        const [on, off] = [yield* addS(null, "on", "d on"), yield* addS(null, "off", "d off")]
        yield* addS(null, "unset", "d unset")
        const probe = yield* tools.addServer(null, { name: "probe", config: { type: "http", url: "https://probe.example" }, auto_allow: true })
        const quiet = yield* tools.addServer(null, { name: "quiet", config: { type: "http", url: "https://quiet.example" }, auto_allow: false })
        yield* sw("profile", me, on.id, true)
        yield* sw("profile", me, off.id, false)
        yield* sw("profile", me, probe.id, true)
        yield* sw("profile", me, quiet.id, false)
        yield* sw("profile", other, off.id, true)
        yield* sw("profile", other, quiet.id, true)

        const mine = yield* insertTask({ profile_id: me, task_type: "assistant", title: "assistant" })
        let res = yield* tools.forRun(mine)
        assert.deepStrictEqual(
          [Object.keys(res.mcp_servers), res.allowed, res.disallowed, res.skills_dir],
          [["probe"], [toolPrefix("probe")], [], `${(yield* DataDir).profileDir(me)}/agent`],
        )
        assert.deepStrictEqual(yield* written(res.skills_dir), ["on"])
        const rout = yield* tools.forRun(yield* insertTask({ profile_id: me, task_type: "routine", parent_id: mine.id, title: "routine" }))
        assert.deepStrictEqual([Object.keys(rout.mcp_servers), rout.allowed, rout.skills_dir], [["probe"], [toolPrefix("probe")], res.skills_dir])

        const dir = res.skills_dir
        yield* sw("profile", me, on.id, false)
        assert.deepStrictEqual([(yield* tools.forRun(mine)).skills_dir, yield* written(dir)], [null, []])
        yield* sw("profile", me, on.id, true)
        yield* tools.updateSkill(null, on.id, { enabled: false })
        assert.isNull((yield* tools.forRun(mine)).skills_dir)
        yield* tools.updateSkill(null, on.id, { enabled: true })

        const theirRun = yield* tools.forRun(yield* insertTask({ profile_id: other, task_type: "assistant", title: "theirs" }))
        assert.deepStrictEqual([Object.keys(theirRun.mcp_servers), yield* written(theirRun.skills_dir)], [["quiet"], ["off"]])
        res = yield* tools.forRun(yield* tasks.create({ profile_id: me, title: "Ask" }, Actor.user))
        assert.isTrue(Object.keys(res.mcp_servers).length === 0 && res.skills_dir === null)
        const m = yield* menuOf(mine.id)
        assert.isTrue(m.includes("on") && !m.includes("off") && !m.includes("unset"), String(m))

        const { profile: p2, project: projA } = yield* board("p2")
        const projB = (yield* (yield* Projects).create({ profile_id: p2, name: "b", key: "B", repo_path: `${yield* tempDir}/b` })).id
        const [own, renamed, disabled, global] = [
          yield* addS(projA, "own"),
          yield* addS(projA, "renamed"),
          yield* addS(projA, "disabled"),
          yield* addS(null, "global"),
        ]
        yield* addS(null, "never-on")
        yield* addS(projB, "global")
        for (const p of [projA, projB]) yield* sw("project", p, global.id, true)
        const [taskA, taskB] = [
          yield* tasks.create({ project_id: projA, title: "A" }, Actor.user),
          yield* tasks.create({ project_id: projB, title: "B" }, Actor.user),
        ]
        const reported = ["own", "renamed", "disabled", "global", "external"]
        yield* tools.recordSeen(taskA.id, { skills: reported, mcp_servers: [{ name: "huntaway" }, { name: "claude.ai Gmail", status: "needs-auth" }] })
        yield* tools.recordSeen(taskB.id, { skills: reported })
        assert.deepStrictEqual(yield* menuOf(taskA.id), ["disabled", "external", "global", "own", "renamed"])
        const seen = (yield* repo.overrides(projA)).seen[""]
        assert.deepStrictEqual([seen?.mcp_servers.map((s) => s.name), seen?.board_skills], [["claude.ai Gmail"], ["disabled", "own", "renamed", "global"]])
        yield* tools.updateSkill(projA, disabled.id, { enabled: false })
        yield* tools.updateSkill(projA, renamed.id, { content: md("new-name") })
        assert.deepStrictEqual(yield* menuOf(taskA.id), ["external", "global", "new-name", "own"])
        yield* tools.removeSkill(projA, own.id)
        yield* tools.removeSkill(projA, disabled.id)
        yield* tools.removeSkill(null, global.id)
        assert.deepStrictEqual(
          [yield* menuOf(taskA.id), (yield* repo.overrides(projA)).seen[""]?.skills.map((s) => s.name)],
          [["external", "new-name"], ["external"]],
        )
        assert.deepStrictEqual(yield* menuOf(taskB.id), ["disabled", "external", "global", "own", "renamed"])

        const { profile: rp, project: rproj } = yield* board("r")
        yield* addS(rproj, "own")
        yield* addS(null, "audit")
        const rtask = yield* tasks.create({ project_id: rproj, title: "R" }, Actor.user)
        const review = yield* insertTask({ profile_id: rp, project_id: rproj, kind: "review", parent_id: rtask.id, title: "review" })
        yield* sql`INSERT INTO thread_tools (task_id, skills) VALUES (${review.id}, '["audit"]')`
        const revRun = yield* tools.forRun(review)
        assert.isTrue(revRun.skills_dir?.endsWith(`/agent-threads/${review.id}`), String(revRun.skills_dir))
        assert.deepStrictEqual([yield* written(revRun.skills_dir), yield* written((yield* tools.forRun(rtask)).skills_dir)], [["audit", "own"], ["own"]])
        yield* tools.recordSeen(review.id, { skills: ["audit", "own"] })
        assert.deepStrictEqual(
          (yield* repo.overrides(rproj)).seen[""]?.skills.map((s) => s.name),
          ["own"],
        )
        yield* delTask(rtask.id)
        assert.isFalse(yield* fs.exists(revRun.skills_dir ?? ""))
      }),
    ),
  )

  it.effect("gives learning threads built-in skills in a project or project-less, and lets user/project skills override (HE-129, HE-135)", () =>
    run(
      Effect.gen(function* () {
        const tools = yield* AgentTools
        const fs = yield* FileSystem.FileSystem
        const { profile, project } = yield* board()
        const [guide, quiz] = [builtinId("learning-guide"), builtinId("learning-quiz")]
        assert.deepStrictEqual(
          (yield* tools.global).skills.map((s) => `${s.id}:${s.name}:${s.builtin}`),
          [`${guide}:learning-guide:true`, `${quiz}:learning-quiz:true`],
        )
        assert.deepStrictEqual(
          (yield* tools.project(project)).global_skills.map((s) => s.id),
          [guide, quiz],
        )
        yield* failAs(tools.updateSkill(null, quiz, { content: md("learning-quiz") }), "ToolInvalid")
        yield* failAs(tools.removeSkill(null, quiz), "ToolInvalid")

        const task = yield* (yield* Tasks).create({ project_id: project, title: "A" }, Actor.user)
        const learning = yield* insertTask({ profile_id: profile, project_id: project, task_type: "learning", learning_subject_id: "s1", title: "learn" })
        const res = yield* tools.forRun(learning)
        assert.isTrue(res.skills_dir?.endsWith(`/agent-threads/${learning.id}`), String(res.skills_dir))
        assert.deepStrictEqual([yield* written(res.skills_dir), (yield* tools.forRun(task)).skills_dir], [["learning-guide", "learning-quiz"], null])
        assert.isTrue(yield* fs.exists(`${res.skills_dir ?? ""}/.claude/skills/learning-guide/checklist.md`))
        assert.deepStrictEqual([yield* menuOf(learning.id), yield* menuOf(task.id)], [["learning-guide", "learning-quiz"], []])
        yield* tools.recordSeen(learning.id, { skills: ["learning-guide", "learning-quiz", "elsewhere"] })
        assert.deepStrictEqual(
          (yield* (yield* AgentToolsRepo).overrides(project)).seen[""]?.skills.map((s) => s.name),
          ["elsewhere"],
        )

        yield* sw("profile", profile, quiz, true)
        assert.deepStrictEqual(yield* written((yield* tools.forRun(task)).skills_dir), ["learning-quiz"])
        yield* sw("project", project, quiz, false)
        assert.deepStrictEqual(
          [(yield* tools.forRun(task)).skills_dir, yield* written((yield* tools.forRun(learning)).skills_dir)],
          [null, ["learning-guide", "learning-quiz"]],
        )

        const noProj = yield* insertTask({ profile_id: profile, project_id: null, task_type: "learning", learning_subject_id: "s2", title: "learn2" })
        const scratch = yield* insertTask({ profile_id: profile, project_id: null, task_type: "scratch", title: "ask" })
        const docs = yield* tools.addServer(null, { name: "docs", config: { url: "https://d" }, auto_allow: true })
        const google = yield* tools.addServer(null, { name: "google", config: { command: "uvx" } })
        const pdf = yield* addS(null, "pdf")
        const npRun = yield* tools.forRun(noProj)
        assert.strictEqual(npRun.skills_dir, `${(yield* DataDir).profileDir(profile)}/agent-threads/${noProj.id}`)
        assert.deepStrictEqual(
          [yield* written(npRun.skills_dir), Object.keys(npRun.mcp_servers), yield* menuOf(noProj.id)],
          [["learning-guide", "learning-quiz"], [], ["learning-guide", "learning-quiz"]],
        )
        assert.isTrue(yield* fs.exists(`${npRun.skills_dir ?? ""}/.claude/skills/learning-guide/checklist.md`))
        for (const id of [docs.id, google.id, pdf.id]) yield* sw("profile", profile, id, true)
        const npOn = yield* tools.forRun(noProj)
        assert.deepStrictEqual(
          [Object.keys(npOn.mcp_servers), npOn.allowed, yield* written(npOn.skills_dir)],
          [["docs"], [toolPrefix("docs")], ["learning-guide", "learning-quiz", "pdf"]],
        )
        assert.deepStrictEqual(yield* tools.forRun(scratch), { skills_dir: null, mcp_servers: {}, allowed: [], disallowed: [] })

        yield* addS(null, "learning-quiz", "mine")
        assert.deepStrictEqual(
          (yield* tools.global).skills.map((s) => `${s.name}:${s.builtin === true}`),
          ["learning-quiz:false", "pdf:false", "learning-guide:true"],
        )
        yield* addS(project, "learning-guide", "the project's")
        const again = yield* tools.forRun(learning)
        assert.include(yield* fs.readFileString(`${again.skills_dir ?? ""}/.claude/skills/learning-quiz/SKILL.md`), "description: mine")
        assert.include(yield* fs.readFileString(`${again.skills_dir ?? ""}/.claude/skills/learning-guide/SKILL.md`), "description: the project's")
        assert.isFalse(yield* fs.exists(`${again.skills_dir ?? ""}/.claude/skills/learning-guide/checklist.md`))
        yield* delTask(learning.id)
        yield* delTask(noProj.id)
        assert.isFalse((yield* fs.exists(res.skills_dir ?? "")) || (yield* fs.exists(npRun.skills_dir ?? "")))
      }),
      { skillsDir: checkoutDir },
    ),
  )
})
