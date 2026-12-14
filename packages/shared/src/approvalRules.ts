export const BOARD_SERVER_NAMES: ReadonlyArray<string> = ["huntaway", "issue_agent", "issue-agent"]
export const QUESTION_TOOLS: ReadonlyArray<string> = ["AskUserQuestion", "request_user_input"]
const EXIT_PLAN_TOOL = "ExitPlanMode"

export type Decision = "allow" | "ask" | "never"
const DECISIONS: ReadonlyArray<Decision> = ["allow", "ask", "never"]
export const rank = (d: Decision): number => DECISIONS.indexOf(d)

export interface Rule {
  readonly tool: string
  readonly decision: Decision
}

export interface Rules {
  readonly rules: ReadonlyArray<Rule>
  readonly expiry_minutes: number
}

export const field = (v: unknown, key: string): unknown =>
  typeof v === "object" && v !== null && !Array.isArray(v) ? Object.getOwnPropertyDescriptor(v, key)?.value : undefined

const isDecision = (v: unknown): v is Decision => v === "allow" || v === "ask" || v === "never"

const parseRule = (v: unknown): Rule | null => {
  const tool = field(v, "tool")
  const decision = field(v, "decision")
  return typeof tool === "string" && isDecision(decision) ? { tool, decision } : null
}

export const parseRuleList = (v: unknown): ReadonlyArray<Rule> | null => {
  if (!Array.isArray(v)) return null
  const out: Array<Rule> = []
  for (const item of v) {
    const rule = parseRule(item)
    if (rule === null) return null
    out.push(rule)
  }
  return out
}

const glob = (p: string, t: string): boolean => {
  let pi = 0
  let ti = 0
  let star = -1
  let mark = 0
  while (ti < t.length) {
    if (p[pi] === "*") {
      star = pi++
      mark = ti
    } else if (pi < p.length && p[pi] === t[ti]) {
      pi++
      ti++
    } else if (star >= 0) {
      pi = star + 1
      ti = ++mark
    } else return false
  }
  return /^\**$/.test(p.slice(pi))
}

export const matches = (pattern: string, tool: string): boolean => {
  const p = pattern.trim().toLowerCase()
  const t = tool.toLowerCase()
  if (p === "") return false
  if (!p.includes("*")) return t === p || (p.startsWith("mcp__") && !p.slice(5).includes("__") && t.startsWith(`${p}__`))
  return glob(p, t)
}

export const isBoardTool = (tool: string): boolean => {
  const t = tool.toLowerCase()
  return BOARD_SERVER_NAMES.some((n) => t.startsWith(`mcp__${n}__`) || t === `mcp__${n}`)
}

export const decide = (rules: Rules, tool: string): Rule | null => {
  if (QUESTION_TOOLS.includes(tool) || tool === EXIT_PLAN_TOOL) return null
  let best: Rule | null = null
  for (const r of rules.rules) if (matches(r.tool, tool) && (best === null || rank(r.decision) > rank(best.decision))) best = r
  return best
}

export const forMode = (rules: Rules, mode: string): Rules => ({
  rules: rules.rules.filter((r) => mode !== "plan" || r.decision !== "allow"),
  expiry_minutes: rules.expiry_minutes,
})

export const strict = (rules: Iterable<Rule>): boolean => {
  for (const r of rules) if (r.decision !== "allow") return true
  return false
}

export const BLOCKED = "Blocked by the user's approval rules"

export const blockedReason = (pattern: string): string =>
  `${BLOCKED} (never: ${pattern}). Don't retry it or try another way to do the same thing: carry on without it, and tell the user what you couldn't do.`

export const HOOK_FAILED =
  "The user's approval rules couldn't be checked for this call (their hook failed), so it was refused. " +
  "Don't try another way to do the same thing: tell the user the rules' hook isn't working."

export interface HookAnswer {
  readonly hookSpecificOutput: {
    readonly hookEventName: "PreToolUse"
    readonly permissionDecision: "allow" | "ask" | "deny"
    readonly permissionDecisionReason: string
  }
}

export const hookTool = (call: unknown): string | null => {
  const tool = field(call, "tool_name")
  return typeof tool === "string" ? tool : null
}

export const hookDecision = (rules: Rules, call: unknown): HookAnswer | null => {
  const tool = hookTool(call)
  const r = tool === null || isBoardTool(tool) ? null : decide(rules, tool)
  if (r === null) return null
  const [permissionDecision, permissionDecisionReason] =
    r.decision === "allow"
      ? (["allow", `Allowed by the user's approval rules (${r.tool})`] as const)
      : r.decision === "ask"
        ? (["ask", `The user's approval rules ask them first (${r.tool})`] as const)
        : (["deny", blockedReason(r.tool)] as const)
  return { hookSpecificOutput: { hookEventName: "PreToolUse", permissionDecision, permissionDecisionReason } }
}
