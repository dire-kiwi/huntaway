import { describe, expect, it } from "@effect/vitest"
import { type Host, LinkId, ProfileId, PROTOCOL, TaskId, Timestamp } from "@huntaway/contracts"
import {
  afterSend,
  AGENTS,
  agentInfo,
  agentSuffix,
  askerName,
  assistantHome,
  boardHosts,
  hostHas,
  isArchived,
  listsModels,
  outOfUsage,
  setMergeWaits,
  splitAttachments,
  usableHost,
  withAttachments,
} from "../src/index.ts"
import { config, hostEntry, profile, task } from "./fixtures.ts"

const host = (id: string, more: Partial<Host> = {}): Host =>
  hostEntry(id, { name: id, local: id === "hub", mode: id === "hub" ? "local" : "ssh", url: null, version: null, ...more })

const onHost = <T extends object>(x: T, host_id: string): T & { readonly host_id: string } => ({ ...x, host_id })
const at = (host_id: string, id: string, assistant_host: string | null = null) =>
  onHost(profile({ id: ProfileId.make(id), name: "personal", assistant_host: assistant_host === null ? null : LinkId.make(assistant_host) }), host_id)
const setFollower = (id: string, more: Parameters<typeof task>[0]) => task({ id: TaskId.make(id), key: id, lead_id: TaskId.make("a"), ...more })
const setLead = (more: Parameters<typeof task>[0] = {}) => task({ id: TaskId.make("a"), key: "API-1", status: "ready_for_merge", merging: true, ...more })

describe("client pure logic", () => {
  it("handles attachments, afterSend, capabilities, host usability, archiving, and usage limits", () => {
    const a = { id: "0a1b", name: "shot.png", path: "/d/attachments/0a1b/shot.png" }
    const b = { id: "2c3d", name: "log.txt", path: "/d/attachments/2c3d/log.txt" }
    const sent = withAttachments("Look at these", [a, b])
    expect(sent).toBe("Look at these\n\nAttached files:\n- /d/attachments/0a1b/shot.png\n- /d/attachments/2c3d/log.txt")
    expect(splitAttachments(sent)).toEqual({ text: "Look at these", files: [a, b] })
    expect(splitAttachments(`${withAttachments("One", [a])}\n\n${withAttachments("", [b])}`)).toEqual({ text: "One", files: [a, b] })
    expect(splitAttachments("Attached files:\n- /etc/passwd")).toEqual({ text: "Attached files:\n- /etc/passwd", files: [] })
    expect([afterSend("hello and more", "hello"), afterSend("changed", "hello")]).toEqual(["and more", "changed"])

    const now = host("other", { capabilities: ["some_feature"] })
    expect([hostHas(now, "some_feature"), hostHas(now, "another_feature"), hostHas(host("hub"), "some_feature"), hostHas(undefined, "some_feature")]).toEqual([
      true,
      false,
      true,
      false,
    ])
    expect([usableHost(host("other")), usableHost(host("other", { protocol: PROTOCOL + 1 })), usableHost(host("other", { agents: false }))]).toEqual([
      true,
      false,
      false,
    ])
    expect(boardHosts([host("hub", { agents: false }), host("other", { connected: false }), host("third")]).map((h) => h.id)).toEqual(["hub", "third"])

    const ts = Date.parse("2026-11-05T00:00:00.000Z")
    expect(isArchived(task({ status: "done", done_at: Timestamp.make("2026-11-02T00:00:00.000Z") }), ts)).toBe(true)
    expect(isArchived(task({ status: "done", done_at: Timestamp.make("2026-11-04T00:00:00.000Z") }), ts)).toBe(false)
    expect(isArchived(task({ status: "todo", done_at: null }), ts)).toBe(false)
    expect(outOfUsage(task({ limit_reset_at: Timestamp.make("2026-11-05T01:00:00.000Z") }), ts)).toBe(true)
    expect(outOfUsage(task({ limit_reset_at: Timestamp.make("2026-11-04T23:00:00.000Z") }), ts)).toBe(false)
  })

  it("resolves assistantHome across local and configured hosts", () => {
    const hosts = [host("hub"), host("home"), host("laptop")]
    expect(assistantHome([at("laptop", "pl"), at("hub", "ph")], hosts, "personal")).toEqual({ hostId: "hub", profileId: "ph" })
    expect(assistantHome([at("laptop", "pl")], hosts, "personal")).toEqual({ hostId: "laptop", profileId: "pl" })
    expect(assistantHome([at("laptop", "pl")], [host("hub"), host("laptop", { connected: false })], "personal")).toBeUndefined()
    const placed = [at("hub", "ph", "home"), at("home", "pr"), at("laptop", "pl")]
    expect(assistantHome(placed, hosts, "personal")).toEqual({ hostId: "home", profileId: "pr" })
    expect(assistantHome(placed, [host("hub"), host("home", { connected: false }), host("laptop")], "personal")).toEqual({
      hostId: "home",
      unavailable: "offline",
    })
    expect(assistantHome(placed, [host("hub"), host("laptop")], "personal")).toEqual({ hostId: "home", unavailable: "offline" })
    expect(assistantHome([placed[0] ?? at("hub", "ph")], hosts, "personal")).toEqual({ hostId: "home", unavailable: "no_profile" })
    expect(assistantHome([at("hub", "ph"), at("laptop", "pl", "home")], hosts, "personal")).toEqual({ hostId: "hub", profileId: "ph" })
    expect(assistantHome([at("hub", "ph", "hub")], hosts, "personal")).toEqual({ hostId: "hub", profileId: "ph" })
  })

  it("describes agents and computes setMergeWaits", () => {
    expect(AGENTS.map((a) => a.id)).toEqual(["claude", "codex", "acp"])
    expect(agentInfo("acp")).toMatchObject({ dir: "~/.gemini", env: "GEMINI_HOME", short: "ACP" })
    expect([agentInfo("acp").label.includes("Antigravity"), agentInfo("codex").dir, agentInfo("claude").env]).toEqual([true, "~/.codex", "CLAUDE_CONFIG_DIR"])
    expect([listsModels("claude"), listsModels("codex"), listsModels("acp")]).toEqual([false, true, true])
    expect([agentSuffix(config()), agentSuffix(config({ agent: "codex" })), agentSuffix(config({ agent: "acp" })), agentSuffix(undefined)]).toEqual([
      "",
      " (Codex)",
      " (ACP)",
      "",
    ])
    expect([askerName("claude"), askerName("codex"), askerName("acp"), askerName(undefined)]).toEqual(["Claude", "Codex", "The agent", "Claude"])

    const lead = setLead()
    const set = [
      lead,
      setFollower("b", { status: "in_review" }),
      setFollower("c", { status: "ready_for_merge", merging: true }),
      setFollower("d", { status: "ready_for_merge", merging: true, merge_approval: "pending" }),
      setFollower("e", { status: "done", resolution: "not_done" }),
      task({ id: TaskId.make("x"), status: "todo" }),
    ]
    expect(setMergeWaits(lead, set).map((t) => t.id)).toEqual(["b", "d"])
    expect(setMergeWaits(setFollower("c", { status: "ready_for_merge", merging: true }), set).map((t) => t.id)).toEqual(["b", "d"])
    expect(setMergeWaits(setLead({ running: true }), set)).toEqual([])
    expect(setMergeWaits(setLead({ status: "in_review" }), set)).toEqual([])
    expect(setMergeWaits(task({ id: TaskId.make("y"), status: "ready_for_merge", merging: true }), set)).toEqual([])
  })
})
