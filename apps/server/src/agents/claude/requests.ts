import type { PermissionRequest, Question, ThreadMetadata, ThreadRequest, Timestamp, ToolKind } from "@huntaway/contracts"
import { HashMap, Predicate } from "effect"
import { Draft, get, sameSession, type TranslateWarning, type TranslatorState } from "./state.ts"
import { question, sameJson, str, toolFields, toolTitle } from "./tools.ts"

export const EXIT_PLAN = "ExitPlanMode"
export const ASK_USER = "AskUserQuestion"
export const CODEX_QUESTIONS = "request_user_input"

export interface Prompt {
  readonly id: string
  readonly tool_name: string
  readonly input: unknown
  readonly tool_use_id?: string | undefined
  readonly kind?: string | undefined
  readonly created_at?: Timestamp | undefined
  readonly metadata?: ThreadMetadata | undefined
}

export interface PromptLink {
  readonly tool_call_id?: string
  readonly parent_id?: string
}

export const linkPrompt = (
  state: TranslatorState,
  prompt: { readonly requestId: string; readonly toolUseId: string; readonly input: unknown },
): { readonly state: TranslatorState; readonly link: PromptLink; readonly warnings: ReadonlyArray<TranslateWarning> } => {
  const d = new Draft(state)
  const { requestId, toolUseId: id, input } = prompt
  const all = d.callsWith(id)
  if (all.length === 0) return { state, link: { tool_call_id: id }, warnings: [] }
  const found = all.filter((c) => !c.hasResult && sameSession(c.session, state.session) && sameJson(c.input, input))
  const only = all.length === 1 ? all[0] : undefined
  let call = found.length === 1 ? found[0] : undefined
  if (found.length > 1) d.warn("ambiguous_call", `a prompt for call ${id}, which ${found.length} calls with the id and its input could have asked`)
  else if (call === undefined && only !== undefined && sameJson(only.input, input)) call = only
  else if (call === undefined) {
    call = only !== undefined && !only.hasResult ? only : undefined
    const waiting = [...(get(state.waitingPrompts, id) ?? []), { request: requestId, input, linked: call !== undefined }]
    d.s = { ...d.s, waitingPrompts: HashMap.set(d.s.waitingPrompts, id, waiting) }
  }
  if (call === undefined) return { state: d.s, link: {}, warnings: d.warnings }
  const parent = d.parentOf(call)
  return { state: d.s, link: { tool_call_id: call.item, ...(parent === undefined ? {} : { parent_id: parent }) }, warnings: d.warnings }
}

export const requestForPrompt = (
  state: TranslatorState,
  prompt: Prompt,
): { readonly state: TranslatorState; readonly request: ThreadRequest | null; readonly warnings: ReadonlyArray<TranslateWarning> } => {
  const linked =
    prompt.tool_use_id === undefined
      ? { state, link: {}, warnings: [] }
      : linkPrompt(state, { requestId: prompt.id, toolUseId: prompt.tool_use_id, input: prompt.input ?? {} })
  const input = prompt.input ?? {}
  const base = {
    id: prompt.id,
    ...linked.link,
    ...(prompt.created_at === undefined ? {} : { created_at: prompt.created_at }),
    ...(prompt.metadata === undefined ? {} : { metadata: prompt.metadata }),
  }
  const done = (request: ThreadRequest | null, warnings: ReadonlyArray<TranslateWarning> = []) => ({
    state: linked.state,
    request,
    warnings: [...linked.warnings, ...warnings],
  })
  if (prompt.tool_name === EXIT_PLAN) return done({ ...base, type: "plan", plan: str(input, "plan") ?? "" })
  if (prompt.tool_name === ASK_USER || prompt.tool_name === CODEX_QUESTIONS) {
    const claude = prompt.tool_name === ASK_USER
    const asked: ReadonlyArray<unknown> = Predicate.isObject(input) && Array.isArray(input["questions"]) ? input["questions"] : []
    const texts = asked.map((q) => (Predicate.isObject(q) && typeof q["question"] === "string" ? q["question"] : ""))
    const byText = claude && texts.every((t, i) => t !== "" && texts.indexOf(t) === i)
    const [first, ...rest] = asked.map((q, i): Question => question(q, str(q, "id") ?? (byText ? (texts[i] ?? "") : String(i)), claude))
    return first === undefined
      ? done(null, [{ code: "empty_question", text: "a question prompt with no questions" }])
      : done({ ...base, type: "question", questions: [first, ...rest] })
  }
  const fields = toolFields(prompt.tool_name, input)
  const kind: ToolKind = prompt.kind !== undefined && prompt.kind !== "tool" ? "app" : fields.kind
  const request: PermissionRequest = {
    ...base,
    type: "permission",
    kind,
    name: fields.name,
    input,
    ...(fields.server !== undefined && kind === "mcp" ? { server: fields.server } : {}),
    title: toolTitle(fields),
  }
  return done(request)
}
