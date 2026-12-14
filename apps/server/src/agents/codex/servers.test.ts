import { assert, describe, it } from "@effect/vitest"
import type { Decision, Rules } from "@huntaway/shared"
import { DESKTOP_READS } from "../claude/access.ts"
import { defaultRuleSet } from "../rules.ts"
import { codexPolicy, codexServer, mcpServerConfig, needsUserReviewer, ownTools } from "./servers.ts"
import { policy } from "./spec.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const rules = (list: ReadonlyArray<readonly [string, Decision]>): Rules => ({ rules: list.map(([tool, decision]) => ({ tool, decision })), expiry_minutes: 30 })
const toolsOf = (cfg: Readonly<Record<string, unknown>> | null): Readonly<Record<string, unknown>> => {
  const t = cfg?.["tools"]
  return typeof t === "object" && t !== null ? { ...t } : {}
}
const cfg = () => mcpServerConfig("desktop", { type: "http", url: "u" }, false, [], false) ?? {}
const of = (r: Rules | null, mode: string) => {
  const got = codexPolicy(r, policy(mode, false))
  return "policy" in got ? got.policy : got.refused
}

describe("approval rules on a Codex run", () => {
  it("server tool rules, desktop pre-approval overrides, ownTools, and codexPolicy", () => {
    const r = rules([
      ["mcp__g__get*", "allow"],
      ["mcp__g__read_mail", "allow"],
      ["mcp__g__send_mail", "ask"],
      ["mcp__g__delete_mail", "never"],
      ["mcp__off", "never"],
    ])
    const g = codexServer(r, "g", { command: "g", default_tools_approval_mode: "approve", disabled_tools: ["x"] })
    eq([g?.["default_tools_approval_mode"], g?.["disabled_tools"]], ["prompt", ["x", "delete_mail"]])
    eq(toolsOf(g), { read_mail: { approval_mode: "approve" }, send_mail: { approval_mode: "prompt" } })
    eq(
      [codexServer(r, "off", {}), codexServer(r, "other", { command: "o" }), codexServer(rules([["*", "never"]]), "huntaway", {})],
      [null, { command: "o" }, {}],
    )
    assert.strictEqual(codexServer(rules([["*delete*", "never"]]), "other", {})?.["default_tools_approval_mode"], "prompt")
    eq(
      codexServer(
        rules([
          ["mcp__g__get_mail", "allow"],
          ["mcp__g__list*", "allow"],
        ]),
        "g",
        {},
      ),
      { tools: { get_mail: { approval_mode: "approve" } } },
    )
    eq(
      toolsOf(
        codexServer(
          rules([
            ["mcp__g__delete_draft", "allow"],
            ["mcp__g__*delete*", "never"],
          ]),
          "g",
          {},
        ),
      ),
      {},
    )
    eq([needsUserReviewer(r), needsUserReviewer(rules([["mcp__g__get*", "allow"]]))], [true, false])

    const approve = { approval_mode: "approve" }
    for (const pattern of ["mcp__desktop__*", "mcp__desktop", "mcp__*", "*"]) {
      const c = codexServer(rules([[pattern, "ask"]]), "desktop", cfg())
      assert.strictEqual(c?.["default_tools_approval_mode"], "prompt", pattern)
      for (const t of DESKTOP_READS) assert.notDeepEqual(toolsOf(c)[t], approve, `${pattern}: ${t}`)
    }
    const one = codexServer(
      rules([
        ["mcp__desktop__screen", "never"],
        ["mcp__desktop__zoom", "ask"],
        ["mcp__desktop__read", "allow"],
      ]),
      "desktop",
      cfg(),
    )
    const ot = toolsOf(one)
    eq([ot["screen"], ot["zoom"], ot["read"], ot["windows"]], [undefined, { approval_mode: "prompt" }, approve, approve])
    assert.isTrue(Array.isArray(one?.["disabled_tools"]) && one["disabled_tools"].includes("screen"))
    const allowed = codexServer(rules([["mcp__desktop__act", "allow"]]), "desktop", cfg())
    for (const t of DESKTOP_READS) eq(toolsOf(allowed)[t], approve, t)

    eq(
      [
        ownTools(defaultRuleSet()),
        ownTools(
          rules([
            ["mcp__g__x", "never"],
            ["Bash", "ask"],
          ]),
        ),
        ownTools(rules([["Bash", "allow"]])),
      ],
      [{ asks: false }, { asks: true }, { asks: false }],
    )
    for (const never of ["Bash", "*", "ApplyPatch"]) {
      const got = ownTools(rules([[never, "never"]]))
      assert.isTrue("refused" in got && got.refused.includes(`"${never}: never"`) && got.refused.includes("Claude config"), never)
    }

    const mcp = rules([["mcp__g__send*", "ask"]])
    const bash = rules([["Bash", "ask"]])
    eq(
      [of(null, "bypassPermissions"), of(null, "auto")],
      [
        ["never", "user", "danger-full-access"],
        ["on-request", "auto_review", "workspace-write"],
      ],
    )
    eq(
      [of(mcp, "auto"), of(mcp, "bypassPermissions")],
      [
        ["on-request", "user", "workspace-write"],
        ["never", "user", "danger-full-access"],
      ],
    )
    for (const mode of ["bypassPermissions", "dontAsk", "auto", "acceptEdits", "default"]) eq(of(bash, mode), ["untrusted", "user", "workspace-write"], mode)
    eq(of(bash, "plan"), ["untrusted", "user", "read-only"])
    assert.isTrue("refused" in codexPolicy(rules([["Bash", "never"]]), policy("default", false)))
  })
})
