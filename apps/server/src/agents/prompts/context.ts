import type { DocumentFile } from "../../prompts/documentGuide.ts"
import type { Github, StackLevel } from "../../prompts/codeTask.ts"
import type { SetBrief } from "../../prompts/setNote.ts"
import type { AssistantProject } from "../../prompts/assistant.ts"
import { keyLetter } from "@huntaway/contracts"
import type { Profile, Project, Task, ThreadKind } from "@huntaway/contracts"

// The facts the prompt builders read (huntaway's agent/runner/prompt.ts system_prompt's arguments and `Told`), as one
// plain object, so the builders are tested without a layer. `Prompts` gathers it from the services; the fields that
// belong to later areas hold what the old code gave with that feature off until their plan task fills them.

/** The thread, as its agent is told of it. */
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
  /** A thread under a task: the task, with its worktree when that is ready (`worktree_state`). */
  readonly parent: (Pick<Task, "number" | "title" | "worktree_path" | "branch"> & { readonly worktree_ready: boolean }) | null
  /** A group task's group's projects (not archived). */
  readonly group: ReadonlyArray<Pick<Project, "id" | "name" | "key" | "repo_path">>
  /** The documents its labels ask for, by label, in the task's own folder. Empty for a thread that is not a task. */
  readonly docs: ReadonlyArray<DocumentFile>
  /** The task it merges into (`merges_into`), while that one is not done. */
  readonly target: { readonly number: number; readonly title: string; readonly branch: string | null } | null
  /** It runs on Codex (or an ACP agent) rather than Claude Code: its tools are MCP tools, with none of Claude Code's own. */
  readonly codex: boolean
  /** HE-69: it runs on an ACP agent (`codex` too). */
  readonly acp?: boolean | undefined
  /** It is in plan mode, which a Codex run is told (Claude Code tells Claude itself). */
  readonly plan: boolean
  /** The run's own profile, and every profile on the host. */
  readonly profile: Pick<Profile, "id" | "name">
  readonly profiles: ReadonlyArray<Pick<Profile, "id" | "name" | "agent_access">>
  /** The GitHub account its gh tools act as: the project's, or else its profile's. */
  readonly githubAccount: string | null
  /** For a pen's own thread, its pen as it is now (`penBrief`); "" for any other. */
  readonly pen: string
  /** HE-105: for a stack's own thread, its stack as it is now (`stackBrief`); "" for any other. */
  readonly stackBrief: string
  /** HE-105: for a task that's a level of a stack, its place in it and the stack's thread; null for any other. */
  readonly stackLevel: StackLevel | null
  /**
   * HE-134: for a learning thread on Claude Code whose subject has a `build_model`, that model: it has the
   * `learning-builder` subagent on it. null (or unset) for any other.
   */
  readonly builder?: string | null | undefined
  /** HE-138: for a learning thread, the other projects its subject reads (not archived), in the order given. */
  readonly learningProjects?: ReadonlyArray<Pick<Project, "id" | "name" | "key" | "repo_path">> | undefined
  /** HE-118: for a task of a set across repositories, the set as it is now (the lead first); null (or unset) for any other. */
  readonly set?: SetBrief | null | undefined
  /** Where a task with its own branch opens its pull request, if its repository is on GitHub. null until plan task 4.4 (`Gh`) reads the remotes. */
  readonly github: Github | null
  /** It has the board's gh server. false until plan task 4.4 adds the server (and 6.4 the project's switch for it). */
  readonly ghTools: boolean
  /** The project's workflow opens the pull request once the work is done. false until plan task 6.6 (`WorkflowEngine`). */
  readonly boardPr: boolean
  /** The workflow's In progress text, in place of the start prompt. null until plan task 6.6. */
  readonly workflowStart: string | null
  /** It has the board's docs server (6.3). */
  readonly docsTools: boolean
  /** It has the desktop server: the host's name, whose desktop it is (6.10). */
  readonly desktopHost: string | null
  /** It has the `spaces` server: the host's name, whose Spaces they are (HE-37). */
  readonly spacesHost: string | null
  /** It has the `browser` server, the task's own web browser (HE-62). */
  readonly browserTools: boolean
  /** The `a2ui` experiment is on: it is told it can reply with interactive UI (HE-77). */
  readonly a2ui: boolean
  /** Its temp folder, its `$TMPDIR`. null until plan task 2.8 (`TaskTmp`). */
  readonly tmp: string | null
  /** For the assistant and its routines, its memory as its files say now, last. "" until plan task 6.7 (`Memory`). */
  readonly memory: string
  /** HE-163: for a project's own assistant, its project and that project's open tasks; null (or unset) for any other. */
  readonly assistantProject?: AssistantProject | null | undefined
}

/**
 * What goes before a thread's number in the key its prompts give it (huntaway's agent/runner/prompt.ts key_prefix): its
 * project's key, else `G` for a task of a group (a document task made in a group too, which `keyLetter` takes for `T`),
 * else the letter for its kind.
 */
export const keyPrefix = (kind: ThreadKind, task: Pick<Task, "group_name">, project: Pick<Project, "key"> | null): string =>
  project === null && task.group_name !== null ? "G" : keyLetter(kind, project?.key ?? null)
