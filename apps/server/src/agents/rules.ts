import { Effect } from "effect"
import { Invalid } from "@huntaway/contracts"
import { BLOCKED, BOARD_SERVER_NAMES, decide, field, HOOK_FAILED, isBoardTool, rank, strict } from "@huntaway/shared"
import type { Decision, Rule, Rules } from "@huntaway/shared"
import { toJson } from "../platform/columns.ts"
import { isRecord } from "./adapterSupport.ts"

export const DEFAULT_EXPIRY_MINUTES = 30
export const MAX_EXPIRY_MINUTES = 7 * 24 * 60
export const MAX_RULES = 200
const MAX_PATTERN_BYTES = 200

export const BOARD_SERVER = BOARD_SERVER_NAMES[0] ?? "huntaway"
export const GOOGLE_SERVER = "google"
export const CREATE_TASK_TOOLS: ReadonlyArray<string> = ["create_task"]
export const ASKS_ITSELF: ReadonlyArray<string> = ["delete_task", "create_project", "create_automation", "update_automation", "delete_automation"]

const rule = (tool: string, decision: Decision): Rule => ({ tool, decision })
const g = (pattern: string) => `mcp__${GOOGLE_SERVER}__${pattern}`

export const defaultRules = (): ReadonlyArray<Rule> => [
  ...["search*", "get*", "list*", "read*", "check*", "query*", "*draft*"].map((p) => rule(g(p), "allow")),
  ...[
    "*send*",
    "create*event*",
    "modify*event*",
    "update*event*",
    "delete*event*",
    "*share*",
    "*add*permission*",
    "*update*permission*",
    "*remove*permission*",
    "set*permission*",
    "*message*label*",
    "manage*",
    "update*file*",
    "create*filter*",
    "*transfer*",
  ].map((p) => rule(g(p), "ask")),
  ...["*trash*", "*delete*mail*", "*mail*delete*", "*delete*message*", "*delete*file*", "*delete*drive*", "*drive*delete*"].map((p) => rule(g(p), "never")),
]

export const defaultRuleSet = (): Rules => ({ rules: defaultRules(), expiry_minutes: DEFAULT_EXPIRY_MINUTES })

export const boardRule = (rules: Rules, tool: string): { readonly name: string; readonly rule: Rule } | null => {
  let best: { readonly name: string; readonly rule: Rule } | null = null
  for (const name of BOARD_SERVER_NAMES.map((n) => `mcp__${n}__${tool}`)) {
    const r = decide(rules, name)
    if (r !== null && (best === null || rank(r.decision) >= rank(best.rule.decision))) best = { name, rule: r }
  }
  return best
}

const utf8Length = (s: string) => new TextEncoder().encode(s).length

export const checkRules = (rules: Rules): Effect.Effect<Rules, Invalid> => {
  const list = rules.rules.map((r) => ({ ...r, tool: r.tool.trim() })).filter((r) => r.tool !== "")
  const seen = new Set<string>()
  const twice = list.find((r) => {
    const k = r.tool.toLowerCase()
    if (seen.has(k)) return true
    seen.add(k)
    return false
  })
  if (twice !== undefined)
    return Effect.fail(new Invalid({ field: "rules", reason: `"${twice.tool}" has more than one rule: keep one for each tool or pattern` }))
  if (list.length > MAX_RULES) return Effect.fail(new Invalid({ field: "rules", reason: `at most ${MAX_RULES} rules` }))
  const bad = list.find((r) => utf8Length(r.tool) > MAX_PATTERN_BYTES || /[\s\p{Cc}]/u.test(r.tool))
  if (bad !== undefined)
    return Effect.fail(
      new Invalid({ field: "rules", reason: `"${bad.tool}" isn't a tool name or pattern: no spaces, and at most ${MAX_PATTERN_BYTES} characters` }),
    )
  if (!Number.isInteger(rules.expiry_minutes) || rules.expiry_minutes < 0 || rules.expiry_minutes > MAX_EXPIRY_MINUTES)
    return Effect.fail(new Invalid({ field: "expiry_minutes", reason: `expiry_minutes is from 0 to ${MAX_EXPIRY_MINUTES} (a week)` }))
  return Effect.succeed({ rules: list, expiry_minutes: rules.expiry_minutes })
}

const cut = (s: string, n: number): string => {
  const chars = Array.from(s.split(/\s+/).filter(Boolean).join(" "))
  return chars.length > n ? `${chars.slice(0, n).join("")}…` : chars.join("")
}

export const summarize = (input: unknown): Effect.Effect<string> =>
  Effect.gen(function* () {
    const args = field(input, "arguments")
    if (isRecord(input) && isRecord(args) && "message" in input) return yield* summarize(args)
    if (input === null || input === undefined) return ""
    if (!isRecord(input)) return cut(yield* toJson(input), 300)
    const parts: Array<string> = []
    for (const [k, v] of Object.entries(input).toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
      if (v !== null && v !== undefined) parts.push(`${k}: ${cut(typeof v === "string" ? v : yield* toJson(v), 80)}`)
    return cut(parts.join(", "), 300)
  })

export const blockedToolUses = (message: unknown): ReadonlyArray<string> => {
  const content = field(field(message, "message"), "content")
  if (!Array.isArray(content)) return []
  const ids: Array<string> = []
  for (const block of content) {
    if (field(block, "type") !== "tool_result" || field(block, "is_error") !== true) continue
    const body = field(block, "content")
    const text =
      typeof body === "string"
        ? body
        : Array.isArray(body)
          ? body
              .map((part) => field(part, "text"))
              .filter((t): t is string => typeof t === "string")
              .join("\n")
          : null
    const id = field(block, "tool_use_id")
    if (text !== null && text.includes(BLOCKED) && typeof id === "string") ids.push(id)
  }
  return ids
}

export interface ClaudeHook {
  readonly matcher: string
  readonly hooks: ReadonlyArray<{ readonly type: "command"; readonly command: string; readonly timeout: number }>
}

const quote = (s: string) => `'${s.replaceAll("'", "'\\''")}'`
const hookRules = (rules: Rules): ReadonlyArray<Rule> => rules.rules.filter((r) => !isBoardTool(r.tool))

export const claudeHook = (exe: string, rules: Rules): Effect.Effect<ClaudeHook | null> =>
  Effect.gen(function* () {
    const own = hookRules(rules)
    if (own.length === 0) return null
    let command = `${quote(exe)} approval-hook ${quote(yield* toJson(own))}`
    if (strict(own)) command += ` || { [ $? -eq 2 ] || echo ${quote(HOOK_FAILED)} >&2; exit 2; }`
    return { matcher: claudeMatcher(own), hooks: [{ type: "command", command, timeout: 30 }] }
  })

const isAscii = (s: string): boolean => {
  for (let i = 0; i < s.length; i++) if (s.charCodeAt(i) > 0x7f) return false
  return true
}

const anyCase = (s: string): string =>
  Array.from(s, (c) =>
    c === "k" ? "[kK\\u212A]" : c === "i" ? "[iI\\u0130]" : c >= "a" && c <= "z" ? `[${c}${c.toUpperCase()}]` : /[\\^$.*+?()[\]{}|/]/.test(c) ? `\\${c}` : c,
  ).join("")

export const claudeMatcher = (rules: ReadonlyArray<Rule>): string => {
  const alts = new Set<string>()
  for (const r of rules) {
    const p = r.tool.trim().toLowerCase()
    if (!p.startsWith("mcp__")) return "*"
    const rest = p.slice(5)
    const [star, sep] = [rest.indexOf("*"), rest.indexOf("__")]
    const inServer = star >= 0 && (sep < 0 || star < sep)
    const prefix = inServer ? p.slice(0, 5 + star) : `mcp__${sep < 0 ? rest : rest.slice(0, sep)}`
    if (!isAscii(prefix)) return "*"
    alts.add(anyCase(prefix) + (inServer ? "[\\s\\S]*" : "(?:__[\\s\\S]*)?"))
  }
  return `^(?:${[...alts].join("|")})$`
}

export const claudeDisallowed = (rules: Rules): ReadonlyArray<string> =>
  hookRules(rules)
    .filter((r) => r.decision === "never" && !r.tool.includes("*"))
    .map((r) => r.tool)

export const needsPromptTool = (rules: Rules): boolean => hookRules(rules).some((r) => r.decision === "ask")

export const ghHook = (exe: string): ClaudeHook => ({ matcher: "Bash", hooks: [{ type: "command", command: `${quote(exe)} gh-hook`, timeout: 10 }] })

export const CODE_MODE_ENV = "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE"

export const hookSettings = (hooks: ReadonlyArray<ClaudeHook>, outputStyle: string | null = null, codeMode = false): Effect.Effect<string> =>
  toJson({
    ...(hooks.length > 0 ? { hooks: { PreToolUse: hooks } } : {}),
    ...(outputStyle === null ? {} : { outputStyle }),
    ...(codeMode ? { env: { [CODE_MODE_ENV]: "1" } } : {}),
  })
