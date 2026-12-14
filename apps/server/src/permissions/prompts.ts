import { Predicate, Result } from "effect"
import { Effort, PermissionMode as PermissionModes } from "@huntaway/contracts"
import type { PermissionMode, ThreadMetadata, ThreadRequest } from "@huntaway/contracts"
import { lateAnswers as lateAnswersText } from "../prompts/planAnswer.ts"
import type { PromptRow } from "./PermissionRepo.ts"

export const EXPIRED = "Request expired"
export const EXPIRED_UNANSWERED =
  "Nobody answered this in time, so it was denied. Carry on without this action, and say in your report what you couldn't do and why."
export const SKIPPED =
  "Skipped: the user did not approve this. They sent you a new message instead of answering, so read it now, and don't retry this unless their message asks you to."
export const DONT_ASK_DENIAL = 'Denied automatically: this thread is in "Don\'t ask" mode.'
export const EDIT_REFUSED = "only a tool call of a Claude Code run, allowed, takes an edited input"
export const DENIED = "The user denied this action."
export const ASK_USER = "AskUserQuestion"
export const CODEX_QUESTIONS = "request_user_input"
export const EXIT_PLAN = "ExitPlanMode"

export type PromptKind = "tool" | "project" | "delete_task" | "automation"

export type Decision =
  | {
      readonly behavior: "allow"
      readonly updatedInput: unknown
      readonly updatedPermissions?: ReadonlyArray<{ readonly type: "setMode"; readonly mode: PermissionMode; readonly destination: "session" }>
    }
  | { readonly behavior: "deny"; readonly message: string }

export const allow = (input: unknown): Decision => ({ behavior: "allow", updatedInput: input ?? null })
export const deny = (message: string): Decision => ({ behavior: "deny", message })

export const isQuestion = (tool: string): boolean => tool === ASK_USER || tool === CODEX_QUESTIONS
export const USER_ONLY: ReadonlySet<string> = new Set(["mcp__spaces__space_request_sign_ins"])
export const onlyTheUser = (tool: string, rule: string | null): boolean => isQuestion(tool) || rule !== null || USER_ONLY.has(tool)
export const skippedByMessage = (kind: string, tool: string): boolean => kind !== "tool" || !(isQuestion(tool) || tool === EXIT_PLAN)
export const decisionIn = (mode: PermissionMode): boolean | null => (mode === "bypassPermissions" ? true : mode === "dontAsk" ? false : null)

const oneLine = (s: string) => s.split(/\s+/).filter(Boolean).join(" ")
export const questionsOf = (input: unknown): ReadonlyArray<unknown> =>
  Predicate.isObject(input) && Array.isArray(input["questions"]) ? input["questions"] : []
const textOf = (q: unknown, key: string): string | undefined => (Predicate.isObject(q) && typeof q[key] === "string" ? q[key] : undefined)

export const reason = (tool: string, input: unknown): string => {
  if (isQuestion(tool)) {
    const questions = questionsOf(input)
    const found = questions.map((q) => textOf(q, "question")).find((q) => q !== undefined)
    const first = found === undefined ? "" : oneLine(found)
    if (first === "") return "The agent has questions for you"
    return questions.length <= 1 ? first : `${first} (and ${questions.length - 1} more question${questions.length === 2 ? "" : "s"})`
  }
  if (tool === EXIT_PLAN) {
    const line = textOf(input, "plan")
      ?.split("\n")
      .map((l) => l.trim())
      .find((l) => l !== "")
    let title: string | null = null
    if (line?.startsWith("#") === true) {
      const t = oneLine(line.slice(1).replace(/^#+/, ""))
      title = t.startsWith("Plan:") ? t.slice(5).trim() : t
    }
    return title !== null && title !== "" ? `Plan ready for approval: ${title}` : "Plan ready for approval"
  }
  return `Approve ${tool}?`
}

export const approvalQuestion = (kind: PromptKind, tool: string, input: unknown): string => {
  const workflow = Predicate.isObject(input) && input["workflow"] !== undefined && input["workflow"] !== null
  const remove = Predicate.isObject(input) && input["op"] === "delete"
  if (kind === "delete_task") return "Delete a task?"
  if (kind === "automation" && workflow) return remove ? "Delete a workflow?" : "Approve a workflow?"
  if (kind === "automation") return remove ? "Delete an automation?" : "Approve an automation?"
  return kind === "project" && tool === "create_project" ? "Add a project?" : "Approve a project change?"
}

export const shownKind = (kind: string, input: unknown): string =>
  kind === "automation" && Predicate.isObject(input) && input["workflow"] !== undefined && input["workflow"] !== null ? "workflow" : kind

export const metadataOf = (row: PromptRow, type: ThreadRequest["type"], input: unknown): ThreadMetadata => ({
  tool_name: row.tool_name,
  ...(type === "permission" ? {} : { input }),
  request_id: row.id,
  status: row.status,
  ...(row.kind === "tool" ? {} : { kind: shownKind(row.kind, input) }),
  ...(row.expires_at === null ? {} : { expires_at: row.expires_at }),
  ...(row.rule === null ? {} : { rule: { tool: row.rule, decision: "ask" } }),
  ...(row.note === null ? {} : { note: row.note }),
  message_id: row.write_no,
})

export const checkAnswers = (input: unknown, answers: ReadonlyArray<ReadonlyArray<string>>): Result.Result<ReadonlyArray<ReadonlyArray<string>>, string> => {
  const qs = questionsOf(input)
  if (answers.length !== qs.length) return Result.fail(`answers must have one list for each of the ${qs.length} questions`)
  const out: Array<ReadonlyArray<string>> = []
  for (const [i, q] of qs.entries()) {
    const a = (answers[i] ?? []).map((x) => x.trim()).filter((x) => x !== "")
    if (a.length > 1 && !(Predicate.isObject(q) && q["multiSelect"] === true)) return Result.fail(`"${textOf(q, "question") ?? "?"}" takes one answer`)
    out.push(a)
  }
  return Result.succeed(out)
}

export const toolAnswers = (tool: string, input: unknown, answers: ReadonlyArray<ReadonlyArray<string>>): Record<string, unknown> => {
  const out: Record<string, unknown> = {}
  for (const [i, q] of questionsOf(input).entries()) {
    const a = answers[i]
    if (a === undefined || a.length === 0) continue
    if (tool === CODEX_QUESTIONS) out[textOf(q, "id") ?? ""] = { answers: a }
    else out[textOf(q, "question") ?? ""] = a.join(", ")
  }
  return out
}

export const shownAnswers = (input: unknown, answers: ReadonlyArray<ReadonlyArray<string>>): ReadonlyArray<ReadonlyArray<string>> =>
  questionsOf(input)
    .slice(0, answers.length)
    .map((q, i) => {
      const a = answers[i] ?? []
      return Predicate.isObject(q) && q["isSecret"] === true && a.length > 0 ? ["(hidden)"] : a
    })

export const lateAnswers = (input: unknown, answers: ReadonlyArray<ReadonlyArray<string>>): string => {
  const shown = shownAnswers(input, answers)
  return lateAnswersText(
    questionsOf(input)
      .slice(0, shown.length)
      .map((q, i) => ({ question: textOf(q, "question") ?? "?", answers: shown[i] ?? [] })),
  )
}

export const modeAfterPlan = (own: PermissionMode | null, inherited: PermissionMode, picked: PermissionMode | null): PermissionMode | null | undefined => {
  const current = own ?? inherited
  if (picked !== null) return picked === current && current !== "plan" ? undefined : picked === inherited ? null : picked
  return current === "plan" ? (inherited === "plan" ? "default" : null) : undefined
}

export const isPlanMode = (mode: string): boolean => mode === "plan" || !PermissionModes.literals.some((m) => m === mode)

const EFFORTS: ReadonlyArray<string> = Effort.literals

export const withModelEffort = (
  input: unknown,
  edit: { readonly model?: string | null | undefined; readonly effort?: string | null | undefined },
): Result.Result<unknown, string> => {
  const view = Predicate.isObject(input) ? input["automation"] : undefined
  const action = Predicate.isObject(view) ? view["action"] : undefined
  if (
    !Predicate.isObject(input) ||
    !Predicate.isObject(view) ||
    !Predicate.isObject(action) ||
    input["op"] === "delete" ||
    (input["workflow"] !== undefined && input["workflow"] !== null) ||
    action["kind"] !== "create_task" ||
    !Predicate.isObject(input["apply"])
  ) {
    return Result.fail("automation (a model and effort) is only for approving an automation that creates tasks")
  }
  const next: Record<string, unknown> = { ...action }
  if ("model" in edit) next["model"] = edit.model?.trim() || null
  if ("effort" in edit) {
    const effort = edit.effort || null
    if (effort !== null && !EFFORTS.includes(effort)) return Result.fail(`effort must be one of ${EFFORTS.join(", ")}`)
    next["effort"] = effort
  }
  if (next["model"] === action["model"] && next["effort"] === action["effort"]) return Result.succeed(null)
  const out: Record<string, unknown> = { ...input, automation: { ...view, action: next }, apply: { ...input["apply"], action: next } }
  const changes = input["changes"]
  if (input["op"] === "update" && Array.isArray(changes) && !changes.includes("action")) {
    out["changes"] = [...changes.filter((c): c is string => typeof c === "string"), "action"].toSorted((x, y) => x.localeCompare(y))
  }
  return Result.succeed(out)
}
