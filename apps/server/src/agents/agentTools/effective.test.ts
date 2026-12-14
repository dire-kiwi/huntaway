import { assert, describe, it } from "@effect/vitest"
import { McpServerId, ProjectId, SkillId } from "@huntaway/contracts"
import type { McpServer, TaskSkill } from "@huntaway/contracts"
import { effective, lastRunSkills, mergeSeen, withBoardSkills } from "./effective.ts"
import type { Inventory, SkillRow } from "./effective.ts"

const project = ProjectId.make("a")
const skill = (name: string, owner: ProjectId | null, enabled = true, extra = ""): SkillRow => ({
  id: SkillId.make(`${owner ?? "g"}-${name}`),
  project_id: owner,
  name,
  description: `${name} (board)`,
  content: `---\nname: ${name}\ndescription: d\n${extra}---\n`,
  enabled,
  source_id: null,
  source_path: null,
  created_at: "",
  updated_at: "",
})
const server = (name: string, owner: ProjectId | null): McpServer => ({
  id: McpServerId.make(`${owner ?? "g"}-${name}`),
  project_id: owner,
  name,
  config: { type: "http", url: "https://x" },
  enabled: true,
  auto_allow: false,
  created_at: "",
  updated_at: "",
})
const emptyInv: Inventory = { project: true, ownSkills: [], ownServers: [], globalSkills: [], globalServers: [], profileSwitches: {}, projectSwitches: {} }
const inv = (fields: Partial<Inventory>): Inventory => ({ ...emptyInv, ...fields })
const found = (ns: ReadonlyArray<string>): ReadonlyArray<TaskSkill> => ns.map((name) => ({ name, description: "" }))
const names = (xs: ReadonlyArray<{ readonly name: string | null }>) => xs.map((x) => x.name)

describe("what's on", () => {
  it("resolves board skills, profile/project switches, thread extras, Google server scoping, and seen merges", () => {
    const board = [
      skill("deploy", project),
      skill("hidden", project, true, "user-invocable: false # Only the model\n"),
      skill("no", project, true, "user-invocable: No\n"),
      skill("user-only", project, true, "disable-model-invocation: true\n"),
    ]
    const got = withBoardSkills(found(["zeta", "hidden", "deploy"]), board, false, ["zeta"])
    assert.deepStrictEqual([got[0], names(got)], [{ name: "deploy", description: "deploy (board)" }, ["deploy", "user-only"]])
    assert.deepStrictEqual(names(withBoardSkills([], board, true, [])), ["deploy", "hidden", "no", "user-only"])

    const [on, off, own, mine] = [skill("on", null), skill("off", null), skill("own", project), skill("on", project)]
    const base = inv({ ownSkills: [own], globalSkills: [on, off], profileSwitches: { [on.id]: true } })
    assert.deepStrictEqual(names(effective(base).skills), ["own", "on"])
    assert.deepStrictEqual(names(effective({ ...base, projectSwitches: { [on.id]: false, [off.id]: true } }).skills), ["own", "off"])
    assert.deepStrictEqual(
      effective({ ...base, ownSkills: [own, mine] }).skills.map((s) => s.project_id),
      [project, project],
    )
    assert.deepStrictEqual(
      effective({ ...base, ownSkills: [own, { ...mine, enabled: false }] }).skills.map((s) => s.project_id),
      [project, null],
    )

    const extraInv = inv({
      ownSkills: [skill("own", project), skill("local-off", project, false), skill("dup", project)],
      globalSkills: [skill("global", null), skill("dead", null, false), skill("dup", null)],
    })
    assert.deepStrictEqual(names(effective(extraInv, []).skills), ["own", "dup"])
    const extraGot = effective(extraInv, ["global", "dead", "missing", "dup", "own", "local-off"]).skills
    assert.deepStrictEqual([names(extraGot), extraGot[1]?.project_id], [["own", "dup", "global", "local-off"], project])

    const [ownAudit, globalAudit] = [skill("thread-audit", project, false), skill("thread-audit", null)]
    const both = inv({ ownSkills: [ownAudit], globalSkills: [globalAudit], projectSwitches: { [globalAudit.id]: true } })
    assert.deepStrictEqual([effective(both).skills[0]?.id, effective(both, ["thread-audit"]).skills[0]?.id], [globalAudit.id, ownAudit.id])

    const [google, other] = [server("google", null), server("other", null)]
    const srvInv = inv({ globalServers: [google, other], profileSwitches: { [google.id]: true, [other.id]: true } })
    assert.deepStrictEqual([names(effective(srvInv).servers), names(effective({ ...srvInv, project: false }).servers)], [["other"], ["google", "other"]])

    const [now, later, cutoff] = ["2026-11-12T10:00:00.000Z", "2026-11-12T11:00:00.000Z", "2026-10-29T10:00:00.000Z"]
    const init = {
      skills: ["zeta", "alpha"],
      mcp_servers: [
        { name: "huntaway", status: "connected" },
        { name: "claude.ai Gmail", status: "needs-auth", source: "claudeai" },
      ],
    }
    let seen = mergeSeen(undefined, init, ["alpha"], now, cutoff)
    assert.deepStrictEqual([names(seen.skills), seen.board_skills], [["alpha", "zeta"], ["alpha"]])
    assert.deepStrictEqual(seen.mcp_servers, [{ name: "claude.ai Gmail", status: "needs-auth", source: "claudeai", at: now }])
    seen = mergeSeen(seen, { skills: ["beta"], mcp_servers: [] }, [], later, cutoff)
    assert.deepStrictEqual([names(seen.skills), names(seen.mcp_servers)], [["alpha", "beta", "zeta"], ["claude.ai Gmail"]])
    seen = {
      skills: seen.skills.map((s) => (s.name === "alpha" ? { name: s.name, at: "2000-01-01T00:00:00.000Z" } : s)),
      mcp_servers: seen.mcp_servers,
      at: seen.at,
    }
    seen = mergeSeen(seen, { skills: ["beta"] }, [], later, cutoff)
    assert.deepStrictEqual([names(seen.skills), lastRunSkills(seen), lastRunSkills(undefined)], [["beta", "zeta"], ["beta"], []])
  })
})
