import type { Profile, Project, Task } from "@huntaway/contracts"
import { mentionedProject, mentionedTask, mentionsNote as note } from "../../prompts/mentions.ts"

const REF_WORD = /[\w.:-]+/g
const KEY_LIKE = /^(?:([\w.-]+):)?([A-Z][A-Z0-9]*)(?:-(\d+))?$/
const MOST = 12

export interface MentionKey {
  readonly word: string
  readonly qualifier: string | null
  readonly key: string
  readonly number: number | null
}

export const mentionKeys = (text: string): ReadonlyArray<MentionKey> => {
  const out = new Map<string, MentionKey>()
  for (const m of text.matchAll(REF_WORD)) {
    const word = m[0].replace(/[.:-]+$/, "")
    const parsed = KEY_LIKE.exec(word)
    const at = m.index
    if (parsed === null || /[/@#!^\\]/.test(text[at - 1] ?? "") || text[at + m[0].length] === "/" || out.has(word)) continue
    const [, qualifier, key, number] = parsed
    out.set(word, { word, qualifier: qualifier ?? null, key: key ?? "", number: number === undefined ? null : Number(number) })
  }
  return [...out.values()]
}

export type MentionTask = Pick<Task, "id" | "profile_id" | "project_id" | "number" | "title" | "status">

export interface MentionBoard {
  readonly profiles: ReadonlyArray<Pick<Profile, "id" | "name" | "agent_access">>
  readonly projects: ReadonlyArray<Pick<Project, "id" | "profile_id" | "key" | "name" | "repo_path" | "archived_at">>
  readonly tasks: ReadonlyArray<MentionTask>
}

const grants = (profile: Pick<Profile, "name" | "agent_access">, name: string) =>
  profile.name === name || profile.agent_access.some((n) => n === "*" || n === name)

const describe = (task: Pick<Task, "id" | "profile_id">, board: MentionBoard, m: MentionKey): string | null => {
  const own = board.profiles.find((p) => p.id === task.profile_id)
  if (own === undefined) return null
  const on =
    m.qualifier === null ? own : board.profiles.find((p) => (p.name === m.qualifier || p.id === m.qualifier) && (p.id === own.id || grants(p, own.name)))
  if (on === undefined) return null
  const project = board.projects.find((p) => p.profile_id === on.id && p.key === m.key && p.archived_at === null)
  const where = on.id === own.id ? null : on.name
  if (m.number === null) return project !== undefined ? mentionedProject(m.word, project, where) : null
  const t =
    project !== undefined
      ? board.tasks.find((x) => x.project_id === project.id && x.number === m.number)
      : m.key === "S"
        ? board.tasks.find((x) => x.project_id === null && x.profile_id === on.id && x.number === m.number)
        : undefined
  return t === undefined || t.id === task.id ? null : mentionedTask(m.word, t, project?.name ?? null, where)
}

export const mentionsNote = (task: Pick<Task, "id" | "profile_id">, text: string, board: MentionBoard): string =>
  note(
    mentionKeys(text)
      .flatMap((m) => describe(task, board, m) ?? [])
      .slice(0, MOST),
  )
