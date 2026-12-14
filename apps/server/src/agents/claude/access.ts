import { BOARD_SERVER_NAMES, SETTINGS_SERVER, SETTINGS_TOOLS } from "@huntaway/shared"
import type { PermissionMode, Task } from "@huntaway/contracts"

export const BOARD_SERVER = BOARD_SERVER_NAMES[0] ?? "huntaway"
export const LEGACY_BOARD_SERVER = BOARD_SERVER_NAMES[1] ?? "issue_agent"
export const GH_SERVER = "gh"
export const DOCS_SERVER = "docs"
export const DESKTOP_SERVER = "desktop"
export const SPACES_SERVER = "spaces"
export const BROWSER_SERVER = "browser"
export { SETTINGS_SERVER, SETTINGS_TOOLS }
export const CHROME_SERVER = "claude-in-chrome"

export const GH_READ_ONLY: ReadonlyArray<string> = ["pr_view", "pr_list", "pr_checks", "pr_diff", "issue_view", "issue_list", "run_list", "run_view"]
export const GH_WRITES: ReadonlyArray<string> = ["pr_create", "pr_comment", "pr_edit", "pr_merge", "issue_create", "issue_comment", "api", "gh", "git_push"]
export const DESKTOP_READS: ReadonlyArray<string> = ["health", "apps", "windows", "read", "screen", "zoom", "verify", "op_status"]
export const DESKTOP_WRITES: ReadonlyArray<string> = ["act", "launch", "clipboard"]
export const SPACES_READS: ReadonlyArray<string> = ["list_spaces", "space_list_tools", "space_view"]
export const SPACES_WRITES: ReadonlyArray<string> = [
  "create_space",
  "start_space",
  "stop_space",
  "delete_space",
  "space_bash",
  "space_sign_in",
  "space_request_sign_ins",
]
export const SPACES_ASKS_ITSELF: ReadonlyArray<string> = ["delete_space", "space_sign_in", "space_request_sign_ins"]
export const BROWSER_TOOLS: ReadonlyArray<string> = ["navigate", "snapshot", "click", "type", "press", "hover", "scroll", "evaluate", "screenshot", "close"]

export const REVIEW_ALLOWED: ReadonlyArray<string> = [
  "Read",
  "Grep",
  "Glob",
  "Skill",
  "Agent",
  "Task",
  "Bash(git diff:*)",
  "Bash(git log:*)",
  "Bash(git show:*)",
  "Bash(git status:*)",
  "Bash(git merge-base:*)",
  "Bash(git rev-parse:*)",
  "Bash(gh pr view:*)",
  "Bash(gh pr diff:*)",
  "Bash(gh pr list:*)",
  "Bash(gh pr checks:*)",
]
export const REVIEW_DISALLOWED: ReadonlyArray<string> = ["Edit", "Write", "NotebookEdit"]

export interface RunTools {
  readonly skills_dir: string | null
  readonly mcp_servers: Readonly<Record<string, unknown>>
  readonly allowed: ReadonlyArray<string>
  readonly disallowed: ReadonlyArray<string>
}

export const noRunTools: RunTools = { skills_dir: null, mcp_servers: {}, allowed: [], disallowed: [] }

export const toolPrefix = (server: string): string => `mcp__${server.replaceAll(/[^A-Za-z0-9_-]/gu, "_")}`

export const boardToolsAllowed = (mode: PermissionMode, tools: ReadonlyArray<string>): ReadonlyArray<string> =>
  mode !== "auto" ? [`mcp__${BOARD_SERVER}`] : tools.filter((t) => t !== "wait").map((t) => `mcp__${BOARD_SERVER}__${t}`)

export const approvesOwnWaits = (args: ReadonlyArray<string>): boolean => {
  const auto = args.some((a, i) => a === "--permission-mode" && args[i + 1] === "auto")
  const at = args.indexOf("--allowedTools")
  if (at < 0 || !auto) return false
  const preApproved = new Set([BOARD_SERVER, LEGACY_BOARD_SERVER].flatMap((n) => [`mcp__${n}`, `mcp__${n}__wait`]))
  const listed: Array<string> = []
  for (const a of args.slice(at + 1)) {
    if (a.startsWith("--")) break
    listed.push(...a.split(/[, ]/))
  }
  return !listed.some((t) => preApproved.has(t))
}

export const ghAllowed = (task: Pick<Task, "merging" | "kind">): ReadonlyArray<string> =>
  task.merging && task.kind === "task" ? [...GH_READ_ONLY, "pr_merge"] : GH_READ_ONLY

export const usesServer = (tools: RunTools, name: string, served: boolean): boolean =>
  served && !Object.hasOwn(tools.mcp_servers, name) && !tools.disallowed.includes(toolPrefix(name))

export const desktopAllowed = (): ReadonlyArray<string> => DESKTOP_READS.map((t) => `mcp__${DESKTOP_SERVER}__${t}`)
export const desktopDisallowed = (review: boolean): ReadonlyArray<string> => (review ? DESKTOP_WRITES : [])
export const spacesAllowed = (): ReadonlyArray<string> => [...SPACES_READS, ...SPACES_ASKS_ITSELF].map((t) => `mcp__${SPACES_SERVER}__${t}`)
export const spacesDisallowed = (review: boolean): ReadonlyArray<string> => (review ? SPACES_WRITES : [])

const set = (s: string | null | undefined): string | null => {
  const t = s?.trim()
  return t === undefined || t === "" ? null : t
}

export const githubAccount = (project: { readonly github_account: string | null } | null, profile: { readonly github_account: string | null }): string | null =>
  (project === null ? null : set(project.github_account)) ?? set(profile.github_account)

export const claudeEffort = (effort: string): string => (effort === "ultra" ? "max" : effort === "minimal" ? "low" : effort)

export interface CodexModel {
  readonly id: string
  readonly is_default: boolean
  readonly efforts: ReadonlyArray<string>
  readonly default_effort: string | null
}

export const codexEffort = (effort: string | null, model: string | null, models: ReadonlyArray<CodexModel>): string | null => {
  const m = model !== null ? models.find((x) => x.id === model) : (models.find((x) => x.is_default) ?? models[0])
  return effort !== null && m !== undefined && m.efforts.length > 0 && !m.efforts.includes(effort) ? m.default_effort : effort
}

export const cacheDirsIn = (home: string, env: (name: string) => string | null): ReadonlyArray<string> => {
  const base = (name: string, fallback: string) => {
    const e = env(name)
    return e !== null && e.startsWith("/") ? e : `${home}/${fallback}`
  }
  const cargo = base("CARGO_HOME", ".cargo")
  const data = base("XDG_DATA_HOME", ".local/share")
  return [base("XDG_CACHE_HOME", ".cache"), `${home}/.npm`, `${cargo}/registry`, `${cargo}/git`, `${data}/pnpm`]
}

const byBytes = (a: string, b: string): number => {
  const encoder = new TextEncoder()
  const [x, y] = [encoder.encode(a), encoder.encode(b)]
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0)
    if (d !== 0) return d
  }
  return x.length - y.length
}

export const reviewFilesystem = (write: ReadonlyArray<string>, work: ReadonlyArray<string>): Readonly<Record<string, "read" | "write">> => {
  const m = new Map<string, "read" | "write">()
  for (const p of write) m.set(p, "write")
  for (const p of work) m.set(p, "read")
  return Object.fromEntries([...m.keys()].toSorted(byBytes).map((k) => [k, m.get(k) ?? "read"]))
}
