import { isAssistants, taskKey, type HostProfile as Profile, type HostProject as Project, type HostTask as Task } from "@huntaway/client"
import type { Status } from "@huntaway/contracts"

export interface RefItem {
  kind: "project" | "task"
  value: string
  key: string
  title: string
  project?: { key: string; name: string } | undefined
  status?: Status
  own: boolean
  profile: string
  updated?: string
  id: string
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase()

export function refBoards(profiles: ReadonlyArray<Pick<Profile, "id" | "host_id" | "name" | "agent_access">>, owner: { host_id: string; profile_id: string }) {
  const name = profiles.find((p) => p.host_id === owner.host_id && p.id === owner.profile_id)?.name
  if (name === undefined) return []
  return profiles
    .filter((p) => same(p.name, name) || (p.agent_access ?? []).some((n) => n === "*" || same(n, name)))
    .map((p) => ({ host_id: p.host_id, id: p.id, name: p.name, own: same(p.name, name) }))
}

const qualifier = (p: { id: string; name: string }) => (/^[\w.-]+$/.test(p.name) ? p.name : p.id)
const qualify = (b: { own: boolean; id: string; name: string }, key: string) => (b.own ? key : `${qualifier(b)}:${key}`)

export function refItems(
  profiles: ReadonlyArray<Pick<Profile, "id" | "host_id" | "name" | "agent_access">>,
  projects: ReadonlyArray<Project>,
  tasks: Iterable<Task>,
  owner: { host_id: string; profile_id: string },
): RefItem[] {
  const boards = refBoards(profiles, owner)
  const boardOf = (x: { host_id: string; profile_id: string }) => boards.find((b) => b.host_id === x.host_id && b.id === x.profile_id)
  const out: RefItem[] = []
  const inBoards = projects.filter((p) => boardOf(p))
  for (const p of inBoards) {
    const b = boardOf(p)
    if (b) out.push({ kind: "project", value: qualify(b, p.key), key: p.key, title: p.name, own: b.own, profile: b.name, id: `${p.host_id}:${p.id}` })
  }
  for (const t of tasks) {
    const b = boardOf(t)
    if (!b || t.kind !== "task" || (!b.own && isAssistants(t))) continue
    const p = t.project_id ? inBoards.find((x) => x.host_id === t.host_id && x.id === t.project_id) : undefined
    if (t.project_id && !p) continue
    const key = taskKey(t)
    out.push({
      kind: "task",
      value: qualify(b, key),
      key,
      title: t.title,
      project: p && { key: p.key, name: p.name },
      status: t.status,
      own: b.own,
      profile: b.name,
      updated: t.updated_at,
      id: `${t.host_id}:${t.id}`,
    })
  }
  return out
}

function tier(item: RefItem, q: string): 0 | 1 | 2 | null {
  if (!q) return 1
  const keys = [item.key, item.value].map((k) => k.toLowerCase())
  if (keys.includes(q)) return 0
  const texts = [...keys, item.title, item.project?.key ?? "", item.project?.name ?? "", item.profile].map((s) => s.toLowerCase())
  if (texts.some((s) => s.startsWith(q) || s.split(/[\s/._:-]+/).some((w) => w.startsWith(q)))) return 1
  return texts.some((s) => s.includes(q)) ? 2 : null
}

export function refMatches(items: RefItem[], query: string, limit = 30): RefItem[] {
  const q = query.toLowerCase()
  const rank = (i: RefItem) => (i.kind === "project" ? 0 : i.status === "done" ? 2 : 1)
  return items
    .map((item) => ({ item, tier: tier(item, q) }))
    .filter((x): x is { item: RefItem; tier: 0 | 1 | 2 } => x.tier !== null)
    .toSorted(
      (a, b) =>
        a.tier - b.tier ||
        Number(b.item.own) - Number(a.item.own) ||
        rank(a.item) - rank(b.item) ||
        (b.item.updated ?? "").localeCompare(a.item.updated ?? "") ||
        a.item.key.localeCompare(b.item.key),
    )
    .slice(0, limit)
    .map((x) => x.item)
}

export function refTyped(text: string, caret: number): { start: number; end: number; query: string } | null {
  const m = /(?<=^|[\s([{"'])@([\w.:-]*)$/.exec(text.slice(0, caret))
  if (!m) return null
  const rest = /^[\w.:-]*/.exec(text.slice(caret))?.[0] ?? ""
  return { start: m.index, end: caret + rest.length, query: m[1] ?? "" }
}

export function refPick(text: string, at: { start: number; end: number }, value: string): { text: string; caret: number } {
  const after = text.slice(at.end)
  return { text: text.slice(0, at.start) + value + (/^[ \t]/.test(after) ? "" : " ") + after, caret: at.start + value.length + 1 }
}

export interface RefMention {
  start: number
  end: number
  item: RefItem
}

const REF_WORD = /[\w.:-]+/g
const KEY_LIKE = /(^|:)[A-Z][A-Z0-9]*(-\d+)?$/

function refWords(text: string): { start: number; end: number; word: string }[] {
  const out = []
  for (const m of text.matchAll(REF_WORD)) {
    const word = m[0].replace(/[.:-]+$/, "")
    const start = m.index
    if (!KEY_LIKE.test(word) || /[/@#!^\\]/.test(text[start - 1] ?? "") || text[start + m[0].length] === "/") continue
    out.push({ start, end: start + word.length, word })
  }
  return out
}

export const mayMention = (text: string) => refWords(text).length > 0

export function refMentions(text: string, items: RefItem[]): RefMention[] {
  const words = refWords(text)
  if (!words.length) return []
  const byValue = new Map<string, RefItem>()
  for (const i of items) if (!byValue.has(i.value)) byValue.set(i.value, i)
  return words.flatMap((w) => {
    const item = byValue.get(w.word)
    return item ? [{ start: w.start, end: w.end, item }] : []
  })
}
