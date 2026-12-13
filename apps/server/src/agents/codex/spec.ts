import { parseRuleList } from "@huntaway/shared"
import type { Rules } from "@huntaway/shared"
import { isRecord } from "../adapterSupport.ts"
import { DEFAULT_EXPIRY_MINUTES } from "../rules.ts"

export interface CodexSpec {
  readonly cwd: string
  readonly thread_id: string | null
  readonly model: string | null
  readonly effort: string | null
  readonly approval_policy: string
  readonly approvals_reviewer: string
  readonly sandbox: string
  readonly plan: boolean
  readonly compact: boolean
  readonly developer_instructions: string
  readonly input: boolean
  readonly writable_roots: ReadonlyArray<string>
  readonly filesystem: Readonly<Record<string, string>>
  readonly skills_dir: string | null
  readonly approved_mcp_servers: ReadonlyArray<string>
  readonly disabled_mcp_tools: Readonly<Record<string, ReadonlyArray<string>>>
  readonly review_waits: boolean
  readonly requests_on_output: boolean
  readonly board_tools: Readonly<Record<string, unknown>> | null
  readonly revert_before_turn?: string
  readonly approval_rules?: Rules
  readonly config_overrides?: ReadonlyArray<string>
}

export const defaultSpec = (fields: Partial<CodexSpec> = {}): CodexSpec => ({
  cwd: "",
  thread_id: null,
  model: null,
  effort: null,
  approval_policy: "",
  approvals_reviewer: "",
  sandbox: "",
  plan: false,
  compact: false,
  developer_instructions: "",
  input: false,
  writable_roots: [],
  filesystem: {},
  skills_dir: null,
  approved_mcp_servers: [],
  disabled_mcp_tools: {},
  review_waits: false,
  requests_on_output: false,
  board_tools: null,
  ...fields,
})

const strings = (v: unknown): ReadonlyArray<string> => (Array.isArray(v) && v.every((s) => typeof s === "string") ? v : [])
const optString = (v: unknown): string | null => (typeof v === "string" ? v : null)

export const parseRules = (v: unknown): Rules | null => {
  if (!isRecord(v)) return null
  const rules = parseRuleList(v["rules"])
  if (rules === null) return null
  const e = v["expiry_minutes"]
  if (e === undefined) return { rules, expiry_minutes: DEFAULT_EXPIRY_MINUTES }
  return typeof e === "number" && Number.isInteger(e) && e >= 0 ? { rules, expiry_minutes: e } : null
}

const isNamespace = (v: unknown): v is Readonly<Record<string, unknown>> =>
  isRecord(v) && v["type"] === "namespace" && typeof v["name"] === "string" && Array.isArray(v["tools"])

export const specFromJson = (v: unknown): CodexSpec | null => {
  if (!isRecord(v)) return null
  const [cwd, approval_policy, approvals_reviewer, sandbox] = [v["cwd"], v["approval_policy"], v["approvals_reviewer"], v["sandbox"]]
  if (typeof cwd !== "string" || typeof approval_policy !== "string" || typeof approvals_reviewer !== "string" || typeof sandbox !== "string") return null
  const filesystem: Record<string, string> = {}
  if (isRecord(v["filesystem"])) for (const [k, x] of Object.entries(v["filesystem"])) if (typeof x === "string") filesystem[k] = x
  const disabled: Record<string, ReadonlyArray<string>> = {}
  if (isRecord(v["disabled_mcp_tools"])) for (const [k, x] of Object.entries(v["disabled_mcp_tools"])) disabled[k] = strings(x)
  let spec: CodexSpec = defaultSpec({
    cwd,
    thread_id: optString(v["thread_id"]),
    model: optString(v["model"]),
    effort: optString(v["effort"]),
    approval_policy,
    approvals_reviewer,
    sandbox,
    plan: v["plan"] === true,
    compact: v["compact"] === true,
    developer_instructions: typeof v["developer_instructions"] === "string" ? v["developer_instructions"] : "",
    input: v["input"] === true,
    writable_roots: strings(v["writable_roots"]),
    filesystem,
    skills_dir: optString(v["skills_dir"]),
    approved_mcp_servers: strings(v["approved_mcp_servers"]),
    disabled_mcp_tools: disabled,
    review_waits: v["review_waits"] === true,
    requests_on_output: v["requests_on_output"] === true,
    board_tools: isNamespace(v["board_tools"]) ? v["board_tools"] : null,
  })
  if (typeof v["revert_before_turn"] === "string") spec = { ...spec, revert_before_turn: v["revert_before_turn"] }
  const overrides = strings(v["config_overrides"])
  if (overrides.length > 0) spec = { ...spec, config_overrides: overrides }
  const raw = v["approval_rules"]
  if (raw !== undefined && raw !== null) {
    const rules = parseRules(raw)
    if (rules === null) return null
    spec = { ...spec, approval_rules: rules }
  }
  return spec
}

export type CodexPolicy = readonly [policy: string, reviewer: string, sandbox: string]

export const policy = (mode: string, review: boolean): CodexPolicy => {
  if (mode === "bypassPermissions") return ["never", "user", "danger-full-access"]
  if (review) return ["never", "user", "read-only"]
  switch (mode) {
    case "dontAsk":
      return ["never", "user", "workspace-write"]
    case "acceptEdits":
      return ["on-request", "user", "workspace-write"]
    case "auto":
      return ["on-request", "auto_review", "workspace-write"]
    case "plan":
      return ["untrusted", "user", "read-only"]
    default:
      return ["untrusted", "user", "workspace-write"]
  }
}

export const REVIEW_PROFILE = "huntaway-review"
export const usesProfile = (spec: CodexSpec): boolean => spec.sandbox === "read-only" && Object.keys(spec.filesystem).length > 0

export const threadParams = (spec: CodexSpec, cwd: string, servers: Readonly<Record<string, unknown>>): Record<string, unknown> => {
  const config: Record<string, unknown> = { mcp_servers: servers, "tools.update_plan.enabled": true }
  const profile = usesProfile(spec)
  if (profile) {
    config["default_permissions"] = REVIEW_PROFILE
    config["permissions"] = {
      [REVIEW_PROFILE]: { extends: ":read-only", filesystem: { ":tmpdir": "write", ":slash_tmp": "write", ...spec.filesystem }, network: { enabled: true } },
    }
  } else {
    config["sandbox_workspace_write"] =
      spec.writable_roots.length > 0 ? { network_access: true, writable_roots: spec.writable_roots } : { network_access: true }
  }
  return {
    cwd,
    approvalPolicy: spec.approval_policy,
    approvalsReviewer: spec.approvals_reviewer,
    config,
    developerInstructions: spec.developer_instructions,
    ...(profile ? {} : { sandbox: spec.sandbox }),
    ...(spec.model === null ? {} : { model: spec.model }),
  }
}

export const isClaudeModel = (model: string): boolean => {
  const m = model.trim().toLowerCase()
  return ["fable", "opus", "sonnet", "haiku", "default", "opusplan"].includes(m) || m.startsWith("claude")
}
