import { quizCardOf, SUGGESTIONS_CODE, TaskSuggestions, type QuizCard } from "@huntaway/contracts"
import type { Item as ThreadItem, Snapshot, ThreadRequest, ToolCall } from "@huntaway/contracts"
import { EDIT_IMAGE_TOOL, GENERATE_IMAGE_TOOL, IMAGES_SERVER } from "@huntaway/shared"
import { Option, Schema } from "effect"
import { fieldsOf, listOf, numberOf, shown, stringOf, type Fields } from "./fields"
import type { Subagent, SubagentStatus } from "./subagentView"
import {
  reuseItems,
  shallowEqual,
  type Call,
  type CompactMeta,
  type ConnectionData,
  type Item,
  type PromptData,
  type QuestionData,
  type QuestionOption,
  type QuizData,
  type ReportData,
  type ResultData,
  type ThreadModel,
  type ToolResult,
} from "./threadModel"

const LEGACY = /^legacy:(\d+)(?::(.+))?$/

export function messageIdOf(id: string): number | undefined {
  const m = LEGACY.exec(id)
  return m ? Number(m[1]) : undefined
}

export function keyOf(id: string): string {
  const m = LEGACY.exec(id)
  return m ? (m[2] !== undefined ? `${m[1]}.${m[2]}` : (m[1] ?? id)) : id
}

export function toolName(t: { name: string; kind: string; server?: string | undefined }): string {
  if (t.kind === "mcp" && t.server) return `mcp__${t.server}__${t.name}`
  if (t.kind === "app") return `mcp__app__${t.name}`
  return t.name
}

export const isHtmlRender = (name: string) => /^mcp__(huntaway|issue_agent)__html_render$/.test(name)
export const isGeneratedImage = (name: string) =>
  name === `mcp__${IMAGES_SERVER}__${GENERATE_IMAGE_TOOL}` || name === `mcp__${IMAGES_SERVER}__${EDIT_IMAGE_TOOL}`

function cache<T>(): (of: object, make: () => T) => T {
  const made = new WeakMap<object, T>()
  return (of, make) => {
    const had = made.get(of)
    if (had !== undefined) return had
    const v = make()
    made.set(of, v)
    return v
  }
}

const onceCall = cache<Call>()
const onceResult = cache<ToolResult>()
const onceTurn = cache<ResultData>()
const onceCompact = cache<CompactMeta>()
const oncePrompt = cache<PromptData>()
const onceQuestion = cache<QuestionData>()
const onceConnection = cache<ConnectionData>()
const onceQuiz = cache<QuizData>()
const onceReport = cache<ReportData>()
const onceSuggestions = cache<TaskSuggestions | null>()

const meta = (x: { readonly metadata?: Readonly<Record<string, unknown>> }): Fields => x.metadata ?? {}
function optional<K extends string, V>(key: K, value: V | undefined): Partial<Record<K, V>> {
  const out: Partial<Record<K, V>> = {}
  if (value !== undefined) out[key] = value
  return out
}

const resultOf = (it: ToolCall): ToolResult | undefined => {
  const res = it.result
  return res ? onceResult(res, () => ({ content: res.content, isError: it.status !== "completed" })) : undefined
}

const callOf = (it: ToolCall): Call =>
  onceCall(it, () => {
    const result = resultOf(it)
    return result ? { id: it.id, name: toolName(it), input: it.input, result } : { id: it.id, name: toolName(it), input: it.input }
  })

const resultData = (it: Extract<ThreadItem, { type: "turn_result" }>) =>
  onceTurn(it, (): ResultData => {
    const md = meta(it)
    return {
      subtype: stringOf(md.subtype) ?? (it.ok ? "success" : "error"),
      is_error: !it.ok,
      ...(it.interrupted ? { interrupted: true } : {}),
      ...(it.duration_ms != null ? { duration_ms: it.duration_ms } : {}),
      ...optional("num_turns", numberOf(md.num_turns)),
      ...optional("total_cost_usd", numberOf(md.total_cost_usd)),
    }
  })

const compactMeta = (it: Extract<ThreadItem, { type: "compaction" }>) =>
  onceCompact(it, (): CompactMeta => ({
    ...(it.trigger ? { trigger: it.trigger } : {}),
    ...(it.tokens_before != null ? { pre_tokens: it.tokens_before } : {}),
    ...optional("post_tokens", numberOf(meta(it).post_tokens)),
  }))

const reportData = (it: Extract<ThreadItem, { type: "notice" }>) =>
  onceReport(it, (): ReportData => {
    const md = it.metadata
    if (!md) return { text: it.text }
    return {
      automation: stringOf(md.automation),
      task_id: stringOf(md.task_id),
      key: stringOf(md.key),
      outcome: stringOf(md.outcome),
      text: stringOf(md.text),
    }
  })

const decodeSuggestions = Schema.decodeUnknownOption(TaskSuggestions)
const suggestionsData = (it: Extract<ThreadItem, { type: "notice" }>) => onceSuggestions(it, () => Option.getOrNull(decodeSuggestions(it.metadata)))

function statusOf(r: ThreadRequest): string {
  const res = r.resolution
  if (!res) return "pending"
  if (res.outcome === "allow" || res.outcome === "answer") return r.type === "question" && r.id.startsWith("legacy:") ? "answered" : "allowed"
  return res.outcome === "deny" ? "denied" : "expired"
}

const cancelStatus = (why: string | null | undefined) =>
  (why ?? "").startsWith("Replaced") ? "replaced" : (why ?? "").startsWith("Expired") ? "expired" : "replied"

function splitAnswer(answers: Readonly<Record<string, ReadonlyArray<string>>> | undefined, options: ReadonlyArray<{ readonly label: string }>) {
  const given = Object.values(answers ?? {})[0] ?? []
  const labels = new Set(options.map((o) => o.label))
  const choices = given.filter((a) => labels.has(a))
  const typed = given.filter((a) => !labels.has(a))
  return { choices, text: typed.length ? typed.join("\n") : null }
}

const answersOf = (x: unknown): ReadonlyArray<ReadonlyArray<string>> | undefined =>
  Array.isArray(x) ? listOf(x).map((a) => listOf(a).flatMap((s) => (typeof s === "string" && s !== "" ? [s] : []))) : undefined

function promptOf(r: ThreadRequest, md: Fields, input: unknown): PromptData {
  const rule = fieldsOf(md.rule)
  return {
    request_id: stringOf(md.request_id) ?? r.id,
    status: stringOf(md.status) ?? statusOf(r),
    tool_name: stringOf(md.tool_name) ?? "",
    input,
    ...optional("tool_use_id", stringOf(md.tool_use_id)),
    ...optional("kind", stringOf(md.kind)),
    ...optional("agent", stringOf(md.agent) ?? (md.codex === undefined ? undefined : "codex")),
    ...(md.rule === undefined ? {} : { rule: { tool: shown(rule.tool) } }),
    ...optional("expires_at", stringOf(md.expires_at)),
    ...optional("note", stringOf(md.note)),
    ...(md.late === true ? { late: true } : {}),
    ...optional("feedback", stringOf(md.feedback)),
    ...optional("mode", stringOf(md.mode)),
    ...optional("answers", answersOf(md.answers)),
    ...(md.edited === true ? { edited: true } : {}),
  }
}

const promptData = (r: ThreadRequest) =>
  oncePrompt(r, (): PromptData => {
    if (r.metadata) return promptOf(r, r.metadata, r.type === "permission" ? r.input : r.metadata.input)
    const base = { request_id: r.id, status: statusOf(r), ...(r.tool_call_id ? { tool_use_id: r.tool_call_id } : {}) }
    if (r.type === "permission") return { ...base, tool_name: r.kind === "app" ? r.name : toolName(r), input: r.input }
    if (r.type === "plan") return { ...base, tool_name: "ExitPlanMode", input: { plan: r.plan } }
    return {
      ...base,
      tool_name: "AskUserQuestion",
      input: { questions: r.questions.map((q) => ({ question: q.question, header: q.header, options: q.options ?? [], multiSelect: !!q.multi_select })) },
    }
  })

const optionsOf = (x: unknown): ReadonlyArray<QuestionOption> =>
  listOf(x).map((o) =>
    typeof o === "string" ? { label: o, description: undefined } : { label: shown(fieldsOf(o).label), description: stringOf(fieldsOf(o).description) },
  )

function answerOf(x: unknown): QuestionData["answer"] {
  if (x == null) return undefined
  const a = fieldsOf(x)
  return { choices: listOf(a.choices).flatMap((c) => (typeof c === "string" ? [c] : [])), text: stringOf(a.text) ?? null }
}

const questionData = (r: Extract<ThreadRequest, { type: "question" }>) =>
  onceQuestion(r, (): QuestionData => {
    if (r.metadata) {
      const md = r.metadata
      const options = optionsOf(md.options)
      const res = r.resolution
      const state: Pick<QuestionData, "status" | "answer"> =
        md.status !== undefined
          ? { status: shown(md.status), ...optional("answer", answerOf(md.answer)) }
          : !res
            ? { status: "pending" }
            : res.outcome === "answer"
              ? { status: "answered", answer: splitAnswer(res.answers, options) }
              : { status: cancelStatus(res.message) }
      return {
        question: shown(md.question),
        options,
        multi_select: !!md.multi_select,
        allow_other: md.allow_other !== false,
        ...state,
        ...(md.merge_approval === true ? { merge_approval: true } : {}),
      }
    }
    const [q] = r.questions
    return {
      question: q.question,
      options: (q.options ?? []).map((o) => ({ label: o.label, description: o.description })),
      multi_select: !!q.multi_select,
      allow_other: q.allow_other !== false,
      status: statusOf(r),
    }
  })

const connectionData = (r: Extract<ThreadRequest, { type: "question" }>) =>
  onceConnection(r, (): ConnectionData => {
    const md = r.metadata ?? {}
    const res = r.resolution
    const answers = res?.answers ?? {}
    const status = !res ? "pending" : res.outcome === "answer" ? (answers.q?.[0] === "connected" ? "connected" : "skipped") : cancelStatus(res.message)
    return {
      connection: shown(md.connection),
      reason: stringOf(md.reason) ?? "",
      problem: stringOf(md.problem) ?? null,
      status,
      ...optional("account", answers.account?.[0]),
    }
  })

const quizData = (r: Extract<ThreadRequest, { type: "question" }>, card: QuizCard) =>
  onceQuiz(r, (): QuizData => {
    const text = r.questions[0].question
    const hint = card.hint === undefined ? "" : `\n\n**Hint:** ${card.hint}`
    const prompt = hint !== "" && text.endsWith(hint) ? text.slice(0, -hint.length) : text
    const res = r.resolution
    if (!res) return { card, prompt, status: "pending" }
    if (res.outcome === "answer") return { card, prompt, status: "answered", answer: splitAnswer(res.answers, r.questions[0].options ?? []) }
    const why = res.message ?? ""
    const status = why.startsWith("A hint was given") ? "hinted" : why === "Not answered" ? "unanswered" : cancelStatus(why)
    return { card, prompt, status }
  })

const boardQuestion = (r: ThreadRequest): r is Extract<ThreadRequest, { type: "question" }> =>
  r.type === "question" && messageIdOf(r.id) !== undefined && !meta(r).tool_name

const requestMessage = (r: ThreadRequest): number | undefined => {
  const n = meta(r).message_id
  return typeof n === "number" ? n : messageIdOf(r.id)
}

class Rows {
  items: Item[] = []

  private push(it: Item) {
    this.items.push(it)
  }

  private tool(call: Call) {
    if (isHtmlRender(call.name)) return this.push({ type: "html", key: keyOf(call.id), call })
    if (isGeneratedImage(call.name)) return this.push({ type: "image", key: keyOf(call.id), call })
    const last = this.items.at(-1)
    if (last?.type === "tools") this.items[this.items.length - 1] = { ...last, calls: [...last.calls, call] }
    else this.push({ type: "tools", key: keyOf(call.id), calls: [call] })
  }

  item(it: ThreadItem) {
    const key = keyOf(it.id)
    switch (it.type) {
      case "user_message":
        return this.push({ type: "user", key, text: it.text, auto: meta(it).auto === true ? true : undefined, steered: it.steered })
      case "assistant_message":
        if (!meta(it).from_result) this.push({ type: "text", key, text: it.text })
        return
      case "reasoning":
        return this.push({ type: "thinking", key, text: it.text })
      case "tool_call":
        return this.tool(callOf(it))
      case "notice": {
        if (it.code === "interrupted") return
        if (it.code === "routine_report") return this.push({ type: "report", key, data: reportData(it) })
        if (it.code === SUGGESTIONS_CODE) {
          const data = suggestionsData(it)
          return this.push(data ? { type: "suggestions", key, itemId: it.id, data } : { type: "event", key, level: "info", text: it.text, detail: null })
        }
        if (it.code) return this.push({ type: "text", key: `${key}.0`, text: it.text })
        return this.push({ type: "event", key, level: it.level === "warning" ? "warn" : it.level, text: it.text, detail: it.detail ?? null })
      }
      case "compaction":
        return this.push({ type: "compact", key, meta: compactMeta(it), ...(it.summary ? { summary: it.summary } : {}) })
      case "turn_result": {
        const data = resultData(it)
        const last = this.items.at(-1)
        if (last?.type === "compact" && data.num_turns === 0 && it.ok && data.subtype === "success")
          this.items[this.items.length - 1] = { ...last, result: data }
        else this.push({ type: "result", key, data })
        return
      }
    }
  }

  request(r: ThreadRequest) {
    const n = requestMessage(r)
    const key = n !== undefined ? String(n) : r.id
    const isBoard = boardQuestion(r)
    const quiz = isBoard ? quizCardOf(r) : null
    if (isBoard && quiz !== null) this.push({ type: "quiz", key, id: n ?? 0, data: quizData(r, quiz) })
    else if (isBoard && r.metadata?.connection !== undefined) this.push({ type: "connection", key, id: n ?? 0, data: connectionData(r) })
    else if (isBoard) this.push({ type: "question", key, id: n ?? 0, data: questionData(r) })
    else this.push({ type: "permission", key, data: promptData(r) })
  }
}

function before(r: ThreadRequest, rid: number | undefined, it: ThreadItem): boolean {
  const iid = messageIdOf(it.id)
  if (rid !== undefined && iid !== undefined) return rid < iid
  return !!r.created_at && !!it.created_at && r.created_at < it.created_at
}

function subagentOf(it: ToolCall, running: boolean, waiting: Set<string>): Subagent {
  const s = it.subagent
  const input = fieldsOf(it.input)
  let status: SubagentStatus =
    s?.status ?? (it.status === "running" || it.status === "pending" ? "running" : it.status === "completed" ? "completed" : "failed")
  if (!running && status === "running") status = "stopped"
  const said = meta(it)
  const prompt = said.prompt ?? input.prompt
  const sub: Subagent = {
    id: it.id,
    description: stringOf(said.description) ?? it.title ?? stringOf(input.description) ?? "",
    prompt: typeof prompt === "string" ? prompt : "",
    background: !!(s?.background ?? input.run_in_background),
    status,
    startedAt: it.created_at ?? "",
    parent: it.parent_id ?? null,
  }
  const type = s?.agent_type ?? stringOf(input.subagent_type)
  const model = s?.model ?? stringOf(input.model)
  if (type) sub.agentType = type
  if (model) sub.model = model
  if (s?.activity) sub.activity = s.activity
  if (s?.summary) sub.summary = s.summary
  if (s?.tool_uses != null) sub.toolUses = s.tool_uses
  if (s?.ended_at) sub.endedAt = s.ended_at
  if (waiting.has(it.id)) sub.awaitingApproval = true
  return sub
}

type Shown = Pick<Snapshot, "items" | "requests" | "context">

function sameMap<K, V>(a: ReadonlyMap<K, V>, b: ReadonlyMap<K, V>): boolean {
  if (a.size !== b.size) return false
  for (const [k, v] of b) if (a.get(k) !== v) return false
  return true
}

export function buildItemModel(snap: Shown, running: boolean, prev?: ThreadModel): ThreadModel {
  const main = new Rows()
  const kids = new Map<string, Rows>()
  const rowsOf = (parent: string | undefined) => {
    if (parent === undefined) return main
    let r = kids.get(parent)
    if (!r) kids.set(parent, (r = new Rows()))
    return r
  }
  const results = new Map<string, ToolResult>()
  const callParent = new Map<string, string>()
  const calls: ToolCall[] = []
  let lastSent = 0
  const requests = snap.requests
    .map((r, i) => ({ r, i, id: requestMessage(r) }))
    .toSorted((a, b) => (a.id !== undefined && b.id !== undefined ? a.id - b.id : (a.r.created_at ?? "").localeCompare(b.r.created_at ?? "")) || a.i - b.i)
  let next = 0
  const place = (r: ThreadRequest) => {
    main.request(r)
    if (r.parent_id) rowsOf(r.parent_id).request(r)
  }
  const context = snap.context?.length ?? 0
  snap.items.forEach((it, i) => {
    const body = i >= context
    if (body)
      for (let r = requests[next]; r !== undefined && before(r.r, r.id, it); r = requests[next]) {
        place(r.r)
        next++
      }
    if (body || it.parent_id) rowsOf(it.parent_id).item(it)
    if (it.type === "tool_call") {
      calls.push(it)
      const result = resultOf(it)
      if (result) results.set(it.id, result)
      if (it.parent_id) callParent.set(it.id, it.parent_id)
    } else if (it.type === "user_message" && !it.parent_id) {
      const n = messageIdOf(it.id)
      if (n !== undefined && n > lastSent) lastSent = n
    }
  })
  for (const r of requests.slice(next)) place(r.r)

  const waiting = new Set(snap.requests.flatMap((r) => (!r.resolution && r.parent_id ? [r.parent_id] : [])))
  const subagents = new Map<string, Subagent>()
  for (const it of calls) {
    if (it.kind !== "subagent") continue
    const s = subagentOf(it, running, waiting)
    const old = prev?.subagents.get(s.id)
    subagents.set(s.id, old && shallowEqual(old, s) ? old : s)
  }
  const childItems = new Map<string, Item[]>()
  for (const [id, rows] of kids) {
    const old = prev?.childItems.get(id)
    childItems.set(id, old ? reuseItems(rows.items, old) : rows.items)
  }
  return {
    items: prev ? reuseItems(main.items, prev.items) : main.items,
    results: prev && sameMap(prev.results, results) ? prev.results : results,
    subagents: prev && sameMap(prev.subagents, subagents) ? prev.subagents : subagents,
    callParent: prev && sameMap(prev.callParent, callParent) ? prev.callParent : callParent,
    lastSent,
    childItems: prev && sameMap(prev.childItems, childItems) ? prev.childItems : childItems,
  }
}

const models = new Map<string, { snap: Shown; running: boolean; model: ThreadModel }>()

export function itemModel(taskId: string, snap: Shown, running: boolean): ThreadModel {
  const was = models.get(taskId)
  if (was && was.snap.items === snap.items && was.snap.requests === snap.requests && was.running === running) return was.model
  const model = buildItemModel(snap, running, was?.model)
  models.set(taskId, { snap, running, model })
  return model
}
