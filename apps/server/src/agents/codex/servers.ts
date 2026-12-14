import { decide, IMAGES_SERVER, strict } from "@huntaway/shared"
import type { Decision, Rule, Rules } from "@huntaway/shared"
import { isRecord } from "../adapterSupport.ts"
import {
  BOARD_SERVER,
  BROWSER_SERVER,
  DESKTOP_READS,
  DESKTOP_SERVER,
  GH_SERVER,
  LEGACY_BOARD_SERVER,
  SPACES_ASKS_ITSELF,
  SPACES_READS,
  SPACES_SERVER,
} from "../claude/access.ts"
import { toolPrefix } from "./items.ts"
import type { CodexPolicy } from "./spec.ts"

export const BOARD_TOOL_TIMEOUT_SEC = 3600 + 300

const SERVER_TIMEOUTS: Readonly<Record<string, number>> = {
  [BOARD_SERVER]: BOARD_TOOL_TIMEOUT_SEC,
  [GH_SERVER]: 600,
  [DESKTOP_SERVER]: 300,
  [SPACES_SERVER]: 3600,
  [BROWSER_SERVER]: 900,
  [IMAGES_SERVER]: 900,
}

export const mcpServerConfig = (
  name: string,
  c: unknown,
  approved: boolean,
  disabled: ReadonlyArray<string>,
  reviewWaits: boolean,
): Record<string, unknown> | null => {
  if (!isRecord(c)) return null
  const out: Record<string, unknown> = {}
  const type = typeof c["type"] === "string" ? c["type"] : "stdio"
  if (type === "stdio") {
    if (c["command"] === undefined) return null
    out["command"] = c["command"]
    for (const k of ["args", "env"]) if (c[k] !== undefined && c[k] !== null) out[k] = c[k]
  } else if (type === "http" || type === "streamable-http") {
    if (c["url"] === undefined) return null
    out["url"] = c["url"]
    if (isRecord(c["headers"]) && Object.keys(c["headers"]).length > 0) out["http_headers"] = c["headers"]
  } else return null

  const timeout = SERVER_TIMEOUTS[name]
  if (timeout !== undefined) out["tool_timeout_sec"] = timeout
  if (name === "google") out["startup_timeout_sec"] = 120
  if (approved || name === BOARD_SERVER) out["default_tools_approval_mode"] = "approve"
  if (name === BOARD_SERVER && reviewWaits) out["tools"] = { wait: { approval_mode: "prompt" } }
  if (name === DESKTOP_SERVER) out["tools"] = Object.fromEntries(DESKTOP_READS.map((tool) => [tool, { approval_mode: "approve" }]))
  if (name === SPACES_SERVER) out["tools"] = Object.fromEntries([...SPACES_READS, ...SPACES_ASKS_ITSELF].map((tool) => [tool, { approval_mode: "approve" }]))
  if (disabled.length > 0) out["disabled_tools"] = [...disabled]
  return out
}

const mayMatchServer = (pattern: string, prefix: string): boolean => {
  const literal = pattern.split("*")[0] ?? ""
  const own = `${prefix}__`
  return !pattern.includes("*") ? pattern === prefix || pattern.startsWith(own) : own.startsWith(literal) || literal.startsWith(own)
}

export const codexServer = (rules: Rules, server: string, cfg: Readonly<Record<string, unknown>>): Readonly<Record<string, unknown>> | null => {
  if (server === BOARD_SERVER || server === LEGACY_BOARD_SERVER) return cfg
  const prefix = toolPrefix(server).toLowerCase()
  const mine = rules.rules.filter((r) => mayMatchServer(r.tool.toLowerCase(), prefix))
  if (mine.some((r) => r.decision === "never" && r.tool.toLowerCase() === prefix)) return null
  if (mine.length === 0) return cfg
  const exact = (d: Decision): ReadonlyArray<string> =>
    mine
      .filter((r) => r.decision === d && !r.tool.includes("*"))
      .map((r) => r.tool.toLowerCase())
      .filter((t) => t.startsWith(`${prefix}__`))
      .map((t) => t.slice(prefix.length + 2))
  const out: Record<string, unknown> = { ...cfg }
  const tools: Record<string, unknown> = isRecord(out["tools"]) ? { ...out["tools"] } : {}
  if (strict(mine)) {
    out["default_tools_approval_mode"] = "prompt"
    for (const [t, v] of Object.entries(tools)) {
      const r = decide(rules, `${prefix}__${t.toLowerCase()}`)
      if (isRecord(v) && v["approval_mode"] === "approve" && r !== null && r.decision !== "allow") Reflect.deleteProperty(tools, t)
    }
  }
  for (const [d, mode] of [
    ["allow", "approve"],
    ["ask", "prompt"],
  ] as const) {
    for (const t of exact(d)) if (decide(rules, `${prefix}__${t}`)?.decision === d) tools[t] = { approval_mode: mode }
  }
  out["tools"] = tools
  const never = exact("never")
  if (never.length > 0) out["disabled_tools"] = [...(Array.isArray(out["disabled_tools"]) ? out["disabled_tools"] : []), ...never]
  return out
}

const forOwnTools = (r: Rule): boolean => !r.tool.trim().toLowerCase().startsWith("mcp__")
export const needsUserReviewer = (rules: Rules): boolean => rules.rules.some((r) => r.decision === "ask" || r.decision === "never")

export const ownTools = (rules: Rules): { readonly asks: boolean } | { readonly refused: string } => {
  const r = rules.rules.find((x) => x.decision === "never" && forOwnTools(x))
  if (r !== undefined) {
    return {
      refused:
        `The assistant's approval rule "${r.tool}: never" is for the agent's own tools, which Codex can't be stopped from using: ` +
        "it runs commands it takes as safe without asking. Change the rule to ask, or give the assistant a Claude config.",
    }
  }
  return { asks: rules.rules.some((x) => x.decision === "ask" && forOwnTools(x)) }
}

export const codexPolicy = (rules: Rules | null, mode: CodexPolicy): { readonly policy: CodexPolicy } | { readonly refused: string } => {
  if (rules === null) return { policy: mode }
  let [policy, reviewer, sandbox] = mode
  if (needsUserReviewer(rules) && reviewer === "auto_review") reviewer = "user"
  const own = ownTools(rules)
  if ("refused" in own) return own
  if (own.asks) {
    policy = "untrusted"
    reviewer = "user"
    if (sandbox === "danger-full-access") sandbox = "workspace-write"
  }
  return { policy: [policy, reviewer, sandbox] }
}
