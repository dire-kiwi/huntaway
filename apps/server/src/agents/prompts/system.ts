import type { ThreadKind } from "@huntaway/contracts"
import { a2uiNote } from "../../prompts/a2uiNote.ts"
import { assistant } from "../../prompts/assistant.ts"
import { configChangesNote } from "../../prompts/boardTools.ts"
import { browserNote } from "../../prompts/browserNote.ts"
import { codeTask } from "../../prompts/codeTask.ts"
import { codexPlanMode } from "../../prompts/codexPlanMode.ts"
import { desktopNote } from "../../prompts/desktopNote.ts"
import { docsNote } from "../../prompts/docsNote.ts"
import { documentsOnly } from "../../prompts/documentsOnly.ts"
import { codexGithubNote, githubNote } from "../../prompts/github.ts"
import { group } from "../../prompts/group.ts"
import { labels } from "../../prompts/labels.ts"
import { learningThread } from "../../prompts/learning.ts"
import { pen } from "../../prompts/pen.ts"
import { pens } from "../../prompts/pens.ts"
import { profilesNote } from "../../prompts/profilesNote.ts"
import { reviewThread } from "../../prompts/reviewThread.ts"
import { routine } from "../../prompts/routine.ts"
import { scratch } from "../../prompts/scratch.ts"
import { spacesNote } from "../../prompts/spacesNote.ts"
import { stackThread } from "../../prompts/stackThread.ts"
import { tempFolder } from "../../prompts/tempFolder.ts"
import { keyPrefix } from "./context.ts"
import type { PromptContext } from "./context.ts"

const keyOf = (kind: ThreadKind, c: PromptContext, number: number) => `${keyPrefix(kind, c.task, c.project)}-${number}`

const underTask =
  (role: "review" | "summary" | "workflow") =>
  (_: ThreadKind, c: PromptContext): string =>
    reviewThread({
      role,
      key: `${c.project?.key ?? "T"}-${c.parent?.number ?? 0}`,
      title: c.parent?.title ?? "?",
      worktree: c.parent?.worktree_ready === true ? { path: c.parent.worktree_path, branch: c.parent.branch } : null,
    })

const ownPrompt: { readonly [Tag in ThreadKind["_tag"]]: (kind: ThreadKind, c: PromptContext) => string } = {
  Code: (_, c) =>
    codeTask({
      key: c.project?.key ?? "T",
      number: c.task.number,
      title: c.task.title,
      project: c.project,
      pullRequests: c.project === null || c.project.pull_requests,
      worktree_path: c.task.worktree_path,
      branch: c.task.branch,
      base_branch: c.task.base_branch,
      start_from: c.task.start_from,
      merges_into: c.task.merges_into,
      github_stack: c.task.github_stack,
      target: c.target,
      github: c.github,
      ghTools: c.ghTools,
      boardPr: c.boardPr,
      stack: c.stackLevel,
      set: c.set,
    }),
  Document: (kind, c) =>
    documentsOnly({
      key: keyOf(kind, c, c.task.number),
      title: c.task.title,
      id: c.task.id,
      files: c.docs,
      project: c.project,
      group: c.task.group_name !== null ? { name: c.task.group_name, projects: c.group } : null,
    }),
  Scratch: (kind, c) =>
    scratch({ key: keyOf(kind, c, c.task.number), title: c.task.title, id: c.task.id, sharedFolder: c.task.work_dir !== null, project: c.project }),
  Group: (_, c) => group({ number: c.task.number, title: c.task.title, id: c.task.id, group: c.task.group_name ?? "", projects: c.group }),
  Assistant: (_, c) =>
    assistant({ number: c.task.number, id: c.task.id, workDir: c.task.work_dir, codex: c.codex, acp: c.acp, project: c.assistantProject ?? null }),
  Routine: (_, c) => routine({ number: c.task.number, id: c.task.id, parentId: c.task.parent_id ?? "", workDir: c.task.work_dir }),
  PensRoot: (_, c) => pens({ number: c.task.number, id: c.task.id, codex: c.codex, acp: c.acp }),
  Pen: (_, c) => pen({ number: c.task.number, id: c.task.id, codex: c.codex, acp: c.acp }),
  Stack: (kind, c) => stackThread({ key: keyOf(kind, c, c.task.number), title: c.task.title, id: c.task.id, project: c.project }),
  Learning: (kind, c) =>
    learningThread({
      key: keyOf(kind, c, c.task.number),
      id: c.task.id,
      subject: c.task.title,
      project: c.project,
      acp: c.acp === true,
      builder: c.codex ? null : c.builder,
      reads: c.learningProjects,
    }),
  Review: underTask("review"),
  Summary: underTask("summary"),
  WorkflowStep: underTask("workflow"),
}

const isUnderTask = (kind: ThreadKind) => kind._tag === "Review" || kind._tag === "Summary" || kind._tag === "WorkflowStep"
const grants = (profile: PromptContext["profiles"][number], name: string) => profile.name === name || profile.agent_access.some((n) => n === "*" || n === name)

export const basePrompt = (kind: ThreadKind, c: PromptContext): string => {
  const own = ownPrompt[kind._tag](kind, c)
  return kind._tag === "Document" ? own : own + labels(c.docs)
}

export const instructions = (base: string, kind: ThreadKind, c: PromptContext): string => {
  let s = base
  if (c.codex && c.plan) s += codexPlanMode
  if (c.ghTools && c.codex) s += codexGithubNote(c.githubAccount, c.acp === true)
  else if (c.ghTools) s += githubNote(c.githubAccount)
  if (c.docsTools && !isUnderTask(kind)) s += docsNote(c.codex)
  if (c.desktopHost !== null && c.desktopHost !== "") s += desktopNote(c.codex, c.desktopHost)
  if (c.spacesHost !== null && c.spacesHost !== "") s += spacesNote(c.codex, c.spacesHost)
  if (c.browserTools) s += browserNote(c.codex)
  if (c.a2ui && !isUnderTask(kind)) s += a2uiNote(c.codex)
  if (c.tmp !== null) s += tempFolder(c.tmp, isUnderTask(kind))
  if (!isUnderTask(kind) && kind._tag !== "Assistant" && kind._tag !== "Routine") s += configChangesNote
  if (!isUnderTask(kind)) {
    const others = c.profiles.filter((p) => p.id !== c.profile.id)
    const names = (ps: typeof others) => ps.map((p) => p.name)
    s += profilesNote(c.profile.name, names(others.filter((p) => grants(p, c.profile.name))), names(others.filter((p) => !grants(p, c.profile.name))))
  }
  return s + c.pen + c.stackBrief + c.memory
}

export const systemPrompt = (kind: ThreadKind, c: PromptContext): string => instructions(basePrompt(kind, c), kind, c)
