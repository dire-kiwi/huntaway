import { DateTime } from "effect"
import {
  type Agent,
  type AgentConfig,
  type ApprovalRule,
  type BackgroundItem,
  type BackgroundWork,
  type DocumentLabel,
  type Host,
  type HostEffort,
  type PenColor,
  type PermissionMode,
  type PrChecks,
  type Profile,
  ProfileId,
  type Project,
  ProjectId,
  PROTOCOL,
  type RuleDecision,
  type Status,
  type Task,
  type TaskServer,
  type Todo,
  type TrackedItem,
} from "@huntaway/contracts"
import { decide } from "@huntaway/shared"

// --- Assistant & approval rules ---

export const isAssistant = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "task" && t.task_type === "assistant"
export const isProfileAssistant = (t: Pick<Task, "kind" | "task_type" | "assistant_project_id">): boolean => isAssistant(t) && !t.assistant_project_id
export const assistantProjectOf = (t: Pick<Task, "kind" | "task_type" | "assistant_project_id">): string | null =>
  isAssistant(t) ? (t.assistant_project_id ?? null) : null

export const assistantOwner = (
  t: Pick<Task, "profile_id" | "kind" | "task_type" | "assistant_project_id">,
): { readonly profile_id: ProfileId; readonly project_id?: ProjectId } => {
  const project = assistantProjectOf(t)
  return project === null ? { profile_id: ProfileId.make(t.profile_id) } : { profile_id: ProfileId.make(t.profile_id), project_id: ProjectId.make(project) }
}

export const isRoutine = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "task" && t.task_type === "routine"
export const isAssistants = (t: Pick<Task, "kind" | "task_type">): boolean => isAssistant(t) || isRoutine(t)

export interface AssistantHome {
  readonly hostId: string
  readonly profileId?: string
  readonly unavailable?: "offline" | "no_profile"
}

export function assistantHome(
  profiles: ReadonlyArray<Pick<Profile, "id" | "name" | "assistant_host"> & { readonly host_id: string }>,
  hosts: ReadonlyArray<Pick<Host, "id" | "local" | "connected">>,
  name: string,
): AssistantHome | undefined {
  const local = hosts.find((h) => h.local)
  const picked: string | null | undefined = profiles.find((p) => p.name === name && p.host_id === local?.id)?.assistant_host
  if (picked && picked !== local?.id) {
    if (!hosts.find((h) => h.id === picked)?.connected) return { hostId: picked, unavailable: "offline" }
    const there = profiles.find((p) => p.name === name && p.host_id === picked)
    return there ? { hostId: picked, profileId: there.id } : { hostId: picked, unavailable: "no_profile" }
  }
  const homes = profiles.flatMap((profile) => {
    const host = hosts.find((h) => h.id === profile.host_id)
    return profile.name === name && host?.connected ? [{ profile, host }] : []
  })
  const home = homes.find(({ host }) => host.local) ?? homes[0]
  return home && { hostId: home.profile.host_id, profileId: home.profile.id }
}

export const RULE_DECISIONS: ReadonlyArray<RuleDecision> = ["allow", "ask", "never"]
export const ruleFor = (rules: ReadonlyArray<ApprovalRule>, tool: string): ApprovalRule | undefined => decide({ rules, expiry_minutes: 0 }, tool) ?? undefined

// --- Hosts ---

type HostLike = Pick<Host, "local" | "connected" | "agents" | "protocol" | "capabilities">
export const canRunAgents = (h: Pick<HostLike, "connected" | "agents"> | undefined): boolean => !!h && h.connected && h.agents !== false
export const holdsProjects = (h: Pick<Host, "connected" | "agents" | "role"> | undefined, role?: Host["role"]): boolean =>
  canRunAgents(h) && (role ?? h?.role) !== "access"
export const usableHost = (h: HostLike): boolean => canRunAgents(h) && (h.local || h.protocol === PROTOCOL)
export const boardHosts = <H extends HostLike>(hosts: ReadonlyArray<H>): Array<H> => hosts.filter((h) => (h.local && h.connected) || usableHost(h))
export const hostHas = (h: Pick<HostLike, "local" | "capabilities"> | undefined, name: string): boolean => !!h && (h.local || h.capabilities.includes(name))

// --- Pens & special thread kinds ---

export const PEN_COLORS = {
  blue: { base: "#3b82f6", light: "#1d4ed8", dark: "#93c5fd" },
  orange: { base: "#f97316", light: "#c2410c", dark: "#fdba74" },
  green: { base: "#22c55e", light: "#15803d", dark: "#86efac" },
  pink: { base: "#ec4899", light: "#be185d", dark: "#f9a8d4" },
  violet: { base: "#8b5cf6", light: "#6d28d9", dark: "#c4b5fd" },
  teal: { base: "#14b8a6", light: "#0f766e", dark: "#5eead4" },
  amber: { base: "#f59e0b", light: "#b45309", dark: "#fcd34d" },
  red: { base: "#ef4444", light: "#b91c1c", dark: "#fca5a5" },
  lime: { base: "#84cc16", light: "#4d7c0f", dark: "#bef264" },
  indigo: { base: "#6366f1", light: "#4338ca", dark: "#a5b4fc" },
} as const satisfies Record<PenColor, { readonly base: string; readonly light: string; readonly dark: string }>

export const PEN_COLOR_NAMES: ReadonlyArray<PenColor> = ["blue", "orange", "green", "pink", "violet", "teal", "amber", "red", "lime", "indigo"]
export const isPenColor = (c: unknown): c is PenColor => typeof c === "string" && Object.hasOwn(PEN_COLORS, c)
export const isPensThread = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "task" && t.task_type === "pens"
export const isPenThread = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "task" && t.task_type === "pen"
export const isPenThreads = (t: Pick<Task, "kind" | "task_type">): boolean => isPensThread(t) || isPenThread(t)
export const isStackThread = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "task" && t.task_type === "stack"
export const isLearningThread = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "task" && t.task_type === "learning"

// --- Plugins ---

export function pluginHost(
  b: { readonly loaded: boolean; readonly localHostId: string | null; readonly profiles: ReadonlyArray<{ readonly id: string; readonly host_id: string }> },
  path: string,
): string | null {
  const first = path.split("/")[0] ?? ""
  if (first !== "") {
    const of = b.profiles.filter((p) => p.id === first)
    const at = of.find((p) => p.host_id === b.localHostId) ?? of[0]
    if (at !== undefined) return at.host_id
    if (!b.loaded) return null
  }
  return b.localHostId
}

export interface PluginPeer {
  readonly id: string
  readonly name: string
  readonly self: boolean
  readonly profiles: ReadonlyArray<{ readonly id: string; readonly name: string }>
}

export function pluginPeers(
  b: {
    readonly hosts: ReadonlyArray<{ readonly id: string; readonly name: string; readonly connected: boolean }>
    readonly profiles: ReadonlyArray<{ readonly id: string; readonly name: string; readonly host_id: string }>
  },
  self: string,
  runs: (host: string) => boolean,
): ReadonlyArray<PluginPeer> {
  const peer = (id: string, name: string): PluginPeer => ({
    id,
    name,
    self: id === self,
    profiles: b.profiles.filter((p) => p.host_id === id).map((p) => ({ id: p.id, name: p.name })),
  })
  const own = b.hosts.find((h) => h.id === self)
  return [peer(self, own?.name ?? self), ...b.hosts.filter((h) => h.id !== self && h.connected && runs(h.id)).map((h) => peer(h.id, h.name))]
}

// --- Attachments, labels, agents, projects, notifications ---

const HEADER = "Attached files:"
const ATTACHMENT_LINE = /^- (.*\/attachments\/([0-9a-f]+)\/([A-Za-z0-9._-]+))$/
export const MAX_ATTACHMENT_BYTES = 10 << 20

export interface AttachmentRef {
  readonly id: string
  readonly name: string
  readonly path: string
}

export function withAttachments(text: string, files: ReadonlyArray<{ readonly path: string }>): string {
  if (!files.length) return text
  const list = `${HEADER}\n${files.map((f) => `- ${f.path}`).join("\n")}`
  return text.trim() ? `${text.trimEnd()}\n\n${list}` : list
}

export function splitAttachments(text: string): { readonly text: string; readonly files: ReadonlyArray<AttachmentRef> } {
  const lines = text.trimEnd().split("\n")
  const files: Array<AttachmentRef> = []
  const rest: Array<string> = []
  for (let i = 0; i < lines.length; i++) {
    const block: Array<AttachmentRef> = []
    if (lines[i] === HEADER) {
      for (let j = i + 1; j < lines.length; j++) {
        const m = ATTACHMENT_LINE.exec(lines[j] ?? "")
        if (!m) break
        block.push({ path: m[1] ?? "", id: m[2] ?? "", name: m[3] ?? "" })
      }
    }
    if (!block.length) rest.push(lines[i] ?? "")
    else {
      files.push(...block)
      i += block.length + (lines[i + block.length + 1] === "" ? 1 : 0)
    }
  }
  return files.length ? { text: rest.join("\n").trimEnd(), files } : { text, files }
}

export const afterSend = (typed: string, sent: string): string => (sent && typed.startsWith(sent) ? typed.slice(sent.length).replace(/^\s+/, "") : typed)

export type DocumentType = DocumentLabel
export const LABELS: ReadonlyArray<DocumentLabel> = ["plan", "artifact", "diagram"]
export const taskLabels = (t: Pick<Task, "kind" | "labels">): ReadonlyArray<DocumentLabel> =>
  t.kind !== "task" ? [] : LABELS.filter((l) => t.labels.includes(l))
export const documentsOnly = (t: Pick<Task, "kind" | "task_type" | "work_dir">): boolean =>
  t.kind === "task" && t.task_type !== "scratch" && t.task_type !== "assistant" && !!t.work_dir

export interface AgentInfo {
  readonly id: Agent
  readonly label: string
  readonly short: string
  readonly dir: string
  readonly env: string
}

const INFO: Readonly<Record<Agent, AgentInfo>> = {
  claude: { id: "claude", label: "Claude Code", short: "Claude", dir: "~/.claude", env: "CLAUDE_CONFIG_DIR" },
  codex: { id: "codex", label: "Codex", short: "Codex", dir: "~/.codex", env: "CODEX_HOME" },
  acp: { id: "acp", label: "ACP agent (Antigravity)", short: "ACP", dir: "~/.gemini", env: "GEMINI_HOME" },
}

export const AGENTS: ReadonlyArray<AgentInfo> = [INFO.claude, INFO.codex, INFO.acp]
export const agentOf = (c: Pick<AgentConfig, "agent"> | undefined): Agent => c?.agent ?? "claude"
export const agentInfo = (a: Agent): AgentInfo => INFO[a]
export const agentSuffix = (c: Pick<AgentConfig, "agent"> | undefined): string => {
  const a = agentOf(c)
  return a === "claude" ? "" : ` (${INFO[a].short})`
}
export const askerName = (agent: string | undefined): string => (agent === "codex" ? "Codex" : agent === "acp" ? "The agent" : "Claude")
export const listsModels = (a: Agent): boolean => a !== "claude"
export const ACP_DEFAULT_COMMAND = "agy acp"
export const EFFORTS: ReadonlyArray<HostEffort> = ["low", "medium", "high", "xhigh", "max"]
export const MODEL_ALIASES: ReadonlyArray<string> = ["fable", "opus", "sonnet", "haiku"]

export const worktreesOn = (p: Pick<Project, "use_worktrees" | "is_git">): boolean => p.use_worktrees && p.is_git
export const needsWorktreeSetup = (p: Pick<Project, "use_worktrees" | "is_git" | "has_commits">): boolean => p.use_worktrees && !(p.is_git && p.has_commits)

export const QUESTION_TOOLS: ReadonlyArray<string> = ["AskUserQuestion", "request_user_input"]
export const takesTypedAnswer = (codex: boolean, q: { readonly isOther?: boolean; readonly options: ReadonlyArray<unknown> }): boolean =>
  !codex || q.isOther !== false || !q.options.length

export type NotifyEvent = "attention" | "review" | "merge" | "done"
export const NOTIFY_EVENTS: ReadonlyArray<{ readonly id: NotifyEvent; readonly label: string; readonly hint: string }> = [
  { id: "attention", label: "Needs attention", hint: "Its agent asks a question or for permission, or its run fails" },
  { id: "review", label: "Ready to review", hint: "In review, once its automatic review passes (or with none to wait for)" },
  { id: "merge", label: "Ready for merge", hint: "Moved to Ready for merge" },
  { id: "done", label: "Done", hint: "Merged, or moved to Done" },
]
export const PUSH_PROMPTS: ReadonlyArray<{ readonly id: "off" | "assistant" | "all"; readonly label: string }> = [
  { id: "off", label: "None" },
  { id: "assistant", label: "The assistant's" },
  { id: "all", label: "Every task's" },
]
export const ASSISTANT_PUSH_EVENTS: ReadonlyArray<{ readonly id: "replies" | "reports"; readonly label: string; readonly hint: string }> = [
  { id: "replies", label: "Assistant's replies", hint: "It finished a reply" },
  { id: "reports", label: "Routine reports", hint: "What its routines post: its first line" },
]

// --- Tasks ---

export const STATUSES: ReadonlyArray<{ readonly id: Status; readonly label: string }> = [
  { id: "todo", label: "To do" },
  { id: "in_progress", label: "In progress" },
  { id: "needs_attention", label: "Needs attention" },
  { id: "in_review", label: "In review" },
  { id: "ready_for_merge", label: "Ready for merge" },
  { id: "done", label: "Done" },
  { id: "backlog", label: "Backlog" },
]
export const hostStatuses = (_host?: unknown): typeof STATUSES => STATUSES

export const PERMISSION_MODES = [
  { id: "default", label: "Ask", description: "Approve each tool call in the thread" },
  { id: "acceptEdits", label: "Accept edits", description: "Approve file edits automatically, ask for the rest" },
  { id: "auto", label: "Auto", description: "Claude's classifier approves routine actions and blocks risky ones" },
  { id: "plan", label: "Plan", description: "Explore read-only and propose a plan for approval first" },
  { id: "dontAsk", label: "Don't ask", description: "Never prompt; deny anything not already allowed" },
  { id: "bypassPermissions", label: "Bypass", description: "Approve everything without asking" },
] as const satisfies ReadonlyArray<{ readonly id: PermissionMode; readonly label: string; readonly description: string }>

export const heldTodos = (t: Pick<Task, "status" | "todos">, to: Status): ReadonlyArray<Todo> =>
  t.status !== "in_progress" || to === "in_progress" || to === "needs_attention" ? [] : t.todos.filter((x) => x.status !== "completed")

export const mergeAwaitsApproval = (t: Pick<Task, "merging" | "merge_approval">): boolean => t.merging && t.merge_approval === "pending"
export const mergeQueued = (t: Task): boolean => t.merging && t.status === "ready_for_merge" && !t.running && !mergeAwaitsApproval(t)

export const setMergeWaits = <T extends Task>(t: T, tasks: Iterable<T>): Array<T> => {
  if (!mergeQueued(t)) return []
  const lead = t.lead_id ?? t.id
  return [...tasks].filter(
    (x) =>
      x.id !== t.id &&
      x.kind === "task" &&
      (x.lead_id ?? x.id) === lead &&
      x.status !== "done" &&
      (x.status !== "ready_for_merge" || x.merge_approval === "pending"),
  )
}

export const rejoinsMerge = (t: Pick<Task, "remerge" | "status">): boolean => t.remerge && (t.status === "in_progress" || t.status === "needs_attention")
export const unreadInReview = (t: Pick<Task, "status" | "review_unread">): boolean => t.status === "in_review" && t.review_unread === true
export const isSettled = (t: Pick<Task, "settled_at">): boolean => t.settled_at !== null && t.settled_at !== undefined
export const agentWaiting = (t: Pick<Task, "running" | "agent_wait">): Task["agent_wait"] => (t.running ? t.agent_wait : null)
export const backgroundIdle = (t: Pick<Task, "running" | "background_work">): BackgroundWork | null =>
  t.running && t.background_work?.idle ? t.background_work : null
export const agentWorking = (t: Task): boolean => t.running && !agentWaiting(t) && !backgroundIdle(t)
export const backgroundLabel = (b: BackgroundItem): string => b.description || b.command || (b.kind === "subagent" ? "a subagent" : "a background command")

export function idleTitle(w: BackgroundWork): string {
  const shown = w.tasks.filter((b) => b.kind !== "subagent")
  return `Idle: the agent has ended its turn, and its background work goes on${shown.length ? `: ${shown.map(backgroundLabel).join(", ")}` : ""}`
}

export function serverUrl(s: Pick<TaskServer, "address" | "port">, here: string): string {
  const any = s.address === "0.0.0.0" || s.address === "::"
  const host = any && here && !["localhost", "127.0.0.1", "[::1]"].includes(here) ? here : "localhost"
  return `http://${host.includes(":") && !host.startsWith("[") ? `[${host}]` : host}:${s.port}`
}

export const dependencyQueued = (t: Pick<Task, "waiting" | "status" | "running" | "limit_reset_at">): boolean =>
  t.waiting && t.status === "in_progress" && !t.running && !t.limit_reset_at
export const limitQueued = (t: Pick<Task, "waiting" | "status" | "running" | "limit_reset_at">): boolean =>
  t.waiting && t.status === "in_progress" && !t.running && !!t.limit_reset_at

const millis = (at: string): number => DateTime.toEpochMillis(DateTime.makeUnsafe(at))
const ARCHIVE_AFTER_MS = 2 * 24 * 3600_000
export const outOfUsage = (t: Pick<Task, "waiting" | "running" | "limit_reset_at">, now: number): boolean =>
  !t.waiting && !t.running && !!t.limit_reset_at && millis(t.limit_reset_at) > now
export const isMerged = (t: Pick<Task, "status" | "resolution">): boolean => t.status === "done" && (t.resolution ?? "done") === "done"
export const isArchived = (t: Pick<Task, "status" | "done_at">, now: number): boolean =>
  t.status === "done" && !!t.done_at && millis(t.done_at) <= now - ARCHIVE_AFTER_MS
export const readyToCheck = (t: Pick<Task, "status" | "running" | "review">): boolean =>
  t.status === "in_review" && !t.running && (!t.review || t.review.state === "passed")
export const runningAgentSteers = (t: Pick<Task, "steerable">): boolean => t.steerable
export const stopTitle = (t: Pick<Task, "queued_message" | "steering">, steers: boolean): string =>
  t.queued_message
    ? "Stop and send the queued message now"
    : !steers
      ? "Stop the agent"
      : t.steering.length
        ? "Stop: the agent ends its turn, then reads your message"
        : "Stop: the agent ends its turn, and you can reply to carry on"

export const isSummaryThread = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "review" && t.task_type === "summary"
export const isWorkflowThread = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "review" && t.task_type === "workflow"
export const isScratch = (t: Pick<Task, "kind" | "task_type">): boolean => t.kind === "task" && t.task_type === "scratch"
export const isGroupTask = (t: Pick<Task, "kind" | "project_id" | "group_name">): boolean => t.kind === "task" && !t.project_id && !!t.group_name
export const keyPrefix = (t: Pick<Task, "kind" | "task_type" | "project_id" | "group_name">, project?: Pick<Project, "key">): string =>
  project?.key ?? (t.project_id ? "T" : t.group_name ? "G" : isScratch(t) || isPenThreads(t) || isLearningThread(t) ? "S" : isAssistants(t) ? "A" : "T")
export const taskKey = (t: Pick<Task, "key">): string => t.key
export const ownWorkDir = (t: Pick<Task, "work_dir">): string | null => (t.work_dir && /^[/~]/.test(t.work_dir) ? t.work_dir : null)

export type TrackedStatus = TrackedItem["status"]
export function trackedStatus(item: Pick<TrackedItem, "status">, task: Pick<Task, "status"> | undefined): TrackedStatus {
  if (item.status === "failed" || item.status === "done" || !task) return item.status
  if (task.status === "done") return "done"
  if ((item.status === "working" || item.status === "waiting_task") && (task.status === "needs_attention" || task.status === "in_review")) return "waiting_user"
  return item.status
}

const prKey = (url: string): string | undefined => /^https?:\/\/(?:www\.)?([^/]+\/[^/]+\/[^/]+)\/pull\/(\d+)/i.exec(url)?.slice(1).join("#").toLowerCase()

export function prChecks(t: Pick<Task, "pr_checks" | "pr_url">): PrChecks | null {
  if (!t.pr_checks || !t.pr_url) return null
  const key = prKey(t.pr_url)
  return key !== undefined && key === prKey(t.pr_checks.url) ? t.pr_checks : null
}

export function failedChecks(t: Pick<Task, "pr_checks" | "pr_url" | "status">): PrChecks | null {
  const c = prChecks(t)
  return c?.outcome === "failed" && t.status !== "done" ? c : null
}
