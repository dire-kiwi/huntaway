import type { QuizCard, TaskSuggestions } from "@huntaway/contracts"
import type { Subagent } from "./subagentView"

export interface ToolResult {
  content: string
  isError: boolean
}

export type Call = { id: string; name: string; input: unknown; result?: ToolResult | undefined }

export interface PromptData {
  readonly request_id: string
  readonly status: string
  readonly tool_name: string
  readonly tool_use_id?: string | undefined
  readonly kind?: string | undefined
  readonly agent?: string | undefined
  readonly input: unknown
  readonly rule?: { readonly tool: string } | undefined
  readonly expires_at?: string | undefined
  readonly note?: string | undefined
  readonly late?: true | undefined
  readonly feedback?: string | undefined
  readonly mode?: string | undefined
  readonly answers?: ReadonlyArray<ReadonlyArray<string>> | undefined
  readonly edited?: true | undefined
}

export interface QuestionOption {
  readonly label: string
  readonly description: string | undefined
}

export interface QuestionData {
  readonly question: string
  readonly options: ReadonlyArray<QuestionOption>
  readonly multi_select: boolean
  readonly allow_other: boolean
  readonly status: string
  readonly answer?: { readonly choices: ReadonlyArray<string>; readonly text: string | null } | undefined
  readonly merge_approval?: true | undefined
}

export interface ConnectionData {
  readonly connection: string
  readonly reason: string
  readonly problem: string | null
  readonly status: string
  readonly account?: string | undefined
}

export interface QuizData {
  readonly card: QuizCard
  readonly prompt: string
  readonly status: string
  readonly answer?: { readonly choices: ReadonlyArray<string>; readonly text: string | null } | undefined
}

export interface ResultData {
  readonly subtype: string
  readonly is_error: boolean
  readonly interrupted?: true | undefined
  readonly duration_ms?: number | undefined
  readonly num_turns?: number | undefined
  readonly total_cost_usd?: number | undefined
}

export interface CompactMeta {
  readonly trigger?: string | undefined
  readonly pre_tokens?: number | undefined
  readonly post_tokens?: number | undefined
}

export interface ReportData {
  readonly automation?: string | undefined
  readonly task_id?: string | undefined
  readonly key?: string | undefined
  readonly outcome?: string | undefined
  readonly text?: string | undefined
}

export type Item =
  | { type: "user"; key: string; text: string; auto?: boolean | undefined; steered?: boolean | undefined }
  | { type: "event"; key: string; level: string; text: string; detail?: string | null | undefined }
  | { type: "permission"; key: string; data: PromptData }
  | { type: "question"; key: string; id: number; data: QuestionData }
  | { type: "quiz"; key: string; id: number; data: QuizData }
  | { type: "connection"; key: string; id: number; data: ConnectionData }
  | { type: "text"; key: string; text: string }
  | { type: "thinking"; key: string; text: string }
  | { type: "tools"; key: string; calls: Call[] }
  | { type: "html"; key: string; call: Call }
  | { type: "image"; key: string; call: Call }
  | { type: "result"; key: string; data: ResultData }
  | { type: "compact"; key: string; meta: CompactMeta; summary?: string | undefined; result?: ResultData | undefined }
  | { type: "report"; key: string; data: ReportData }
  | { type: "suggestions"; key: string; itemId: string; data: TaskSuggestions }

export interface ThreadModel {
  items: Item[]
  results: Map<string, ToolResult>
  subagents: Map<string, Subagent>
  callParent: Map<string, string>
  lastSent: number
  childItems: Map<string, Item[]>
}

export function reuseItems(next: Item[], prev: Item[]): Item[] {
  if (!prev.length) return next
  const old = new Map(prev.map((it) => [it.key, it]))
  let same = next.length === prev.length
  const out = next.map((it, i) => {
    const was = old.get(it.key)
    if (!was || was.type !== it.type) return ((same = false), it)
    if (it.type === "tools" && was.type === "tools") {
      const calls = new Map(was.calls.map((c) => [c.id, c]))
      it.calls = it.calls.map((c) => {
        const o = calls.get(c.id)
        return o && shallowEqual(o, c) ? o : c
      })
      if (sameList(was.calls, it.calls)) it = was
    } else if (shallowEqual(was, it)) it = was
    if (it !== prev[i]) same = false
    return it
  })
  return same ? prev : out
}

export function shallowEqual(a: object, b: object): boolean {
  const ka = Object.keys(a)
  return ka.length === Object.keys(b).length && ka.every((k) => Reflect.get(a, k) === Reflect.get(b, k))
}

const sameList = <T>(a: T[], b: T[]) => a.length === b.length && a.every((x, i) => x === b[i])
