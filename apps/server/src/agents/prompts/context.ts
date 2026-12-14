import { keyLetter } from "@huntaway/contracts"
import type { Profile, Project, Task, ThreadKind } from "@huntaway/contracts"
import type { AssistantProject } from "../../prompts/assistant.ts"
import type { Github, StackLevel } from "../../prompts/codeTask.ts"
import type { DocumentFile } from "../../prompts/documentGuide.ts"
import type { SetBrief } from "../../prompts/setNote.ts"

export type PromptTask = Pick<
  Task,
  | "id"
  | "kind"
  | "number"
  | "title"
  | "description"
  | "work_dir"
  | "parent_id"
  | "group_name"
  | "worktree_path"
  | "branch"
  | "base_branch"
  | "start_from"
  | "merges_into"
  | "github_stack"
  | "external_links"
  | "session_id"
>

export type PromptProject = Pick<Project, "id" | "name" | "key" | "repo_path" | "base_branch" | "pull_requests" | "start_prompt">

export interface PromptContext {
  readonly task: PromptTask
  readonly project: PromptProject | null
  readonly parent: (Pick<Task, "number" | "title" | "worktree_path" | "branch"> & { readonly worktree_ready: boolean }) | null
  readonly group: ReadonlyArray<Pick<Project, "id" | "name" | "key" | "repo_path">>
  readonly docs: ReadonlyArray<DocumentFile>
  readonly target: { readonly number: number; readonly title: string; readonly branch: string | null } | null
  readonly codex: boolean
  readonly acp?: boolean | undefined
  readonly plan: boolean
  readonly profile: Pick<Profile, "id" | "name">
  readonly profiles: ReadonlyArray<Pick<Profile, "id" | "name" | "agent_access">>
  readonly githubAccount: string | null
  readonly pen: string
  readonly stackBrief: string
  readonly stackLevel: StackLevel | null
  readonly builder?: string | null | undefined
  readonly learningProjects?: ReadonlyArray<Pick<Project, "id" | "name" | "key" | "repo_path">> | undefined
  readonly set?: SetBrief | null | undefined
  readonly github: Github | null
  readonly ghTools: boolean
  readonly boardPr: boolean
  readonly workflowStart: string | null
  readonly docsTools: boolean
  readonly desktopHost: string | null
  readonly spacesHost: string | null
  readonly browserTools: boolean
  readonly a2ui: boolean
  readonly tmp: string | null
  readonly memory: string
  readonly assistantProject?: AssistantProject | null | undefined
}

export const keyPrefix = (kind: ThreadKind, task: Pick<Task, "group_name">, project: Pick<Project, "key"> | null): string =>
  project === null && task.group_name !== null ? "G" : keyLetter(kind, project?.key ?? null)
