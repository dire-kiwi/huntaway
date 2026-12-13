import type { ThreadKind } from "@huntaway/contracts"
import { lostBackground } from "../../prompts/lostBackground.ts"
import type { LostWork } from "../../prompts/lostBackground.ts"
import { planCommand } from "../../prompts/planCommand.ts"
import { startPrompt } from "../../prompts/startPrompt.ts"
import { keyPrefix } from "./context.ts"
import type { PromptContext, PromptProject } from "./context.ts"
import { projectStart } from "./project.ts"

export const startInstructions = (kind: ThreadKind, project: Pick<PromptProject, "start_prompt"> | null, workflowStart: string | null): string =>
  workflowStart ?? projectStart(kind._tag === "Code" ? project : null)

export const isSlashCommand = (text: string): boolean => {
  if (!text.startsWith("/")) return false
  const name = text.slice(1).split(/\s/)[0] ?? ""
  return name.length > 0 && /^[A-Za-z0-9\-_:.]+$/.test(name)
}

export const planRest = (text: string): string | null => {
  const t = text.trimStart()
  if (!t.startsWith("/plan")) return null
  const rest = t.slice(5)
  return rest === "" || /^\s/u.test(rest) ? rest.trim() : null
}

const isConversation = (kind: ThreadKind) => ["Assistant", "Routine", "PensRoot", "Pen", "Stack", "Learning"].includes(kind._tag)

export const taskStartPrompt = (kind: ThreadKind, c: Pick<PromptContext, "task" | "project" | "workflowStart">, message: string): string => {
  const text = message.trim()
  if (isConversation(kind)) return text
  return startPrompt({
    key: `${keyPrefix(kind, c.task, c.project)}-${c.task.number}`,
    title: c.task.title,
    description: c.task.description,
    links: c.task.external_links,
    instructions: startInstructions(kind, c.project, c.workflowStart),
    text,
    command: isSlashCommand(text),
  })
}

export const withPreface = (preface: string, prompt: string): string =>
  preface === "" ? prompt : isSlashCommand(prompt) ? `${prompt.trimEnd()}\n\n${preface.trimEnd()}` : `${preface}${prompt}`

export const withLostNote = (lost: ReadonlyArray<LostWork>, sessionGoesOn: boolean, prompt: string): string =>
  lost.length === 0 || !sessionGoesOn ? prompt : withPreface(lostBackground(lost), prompt)

export const LOST_NOTE_ITEMS = 10

export interface FirstPromptFacts {
  readonly text: string
  readonly lost: ReadonlyArray<LostWork>
  readonly mentions: (scanned: string) => string
}

export const mentionsScanned = (c: Pick<PromptContext, "task">, text: string): string => (c.task.session_id === null ? `${c.task.description}\n${text}` : text)

export const runPrompt = (kind: ThreadKind, c: Pick<PromptContext, "task" | "project" | "workflowStart" | "docs">, facts: FirstPromptFacts): string => {
  const isTask = c.task.kind === "task"
  const plan = isTask ? planRest(facts.text) : null
  const planFile = c.docs.find(([label]) => label === "plan")
  const text = plan !== null && planFile !== undefined ? planCommand(planFile[1], plan, true) : facts.text
  let prompt = c.task.session_id === null && isTask ? taskStartPrompt(kind, c, text) : text
  prompt = withLostNote(facts.lost.slice(-LOST_NOTE_ITEMS), c.task.session_id !== null, prompt)
  if (isTask && plan === null) {
    const note = facts.mentions(mentionsScanned(c, text))
    if (note !== "") prompt = prompt.trimEnd() + note
  }
  return prompt
}
