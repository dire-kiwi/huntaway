import { useAtomValue } from "@effect/atom-react"
import { Effect } from "effect"
import { mutate } from "@huntaway/client"
import { TaskId } from "@huntaway/contracts"
import { nowMillis } from "../../state/clock"
import { lineReviewAtom, lineReviewKey, type LineComment, type LineReview } from "../../state/drafts"
import { registry } from "../../state/registry"
import type { FileDiff } from "./diffs"

export type { CommentDraft, LineComment } from "../../state/drafts"
export type Side = "old" | "new"
export interface CommentSource {
  key: string
  label: string
}
export interface LinePos {
  hunk: number
  line: number
}
export interface CommentLines {
  readonly where: string
  readonly source: string
  readonly path: string
  readonly side: Side
  readonly start: number
  readonly end: number
  readonly at: { readonly side: Side; readonly line: number }
  readonly lines: ReadonlyArray<string>
}
export type Review = LineReview

const reviewAtom = (hostId: string, taskId: string) => lineReviewAtom(lineReviewKey(hostId, taskId))
export const getReview = (hostId: string, taskId: string): Review => registry.get(reviewAtom(hostId, taskId))
const update = (hostId: string, taskId: string, f: (r: Review) => Review): true => {
  const atom = reviewAtom(hostId, taskId)
  registry.set(atom, f(registry.get(atom)))
  return true
}

if (typeof window !== "undefined")
  window.addEventListener("storage", (e) => {
    if (e.key !== null && e.key.startsWith("ia.review.")) registry.refresh(lineReviewAtom(e.key))
  })

export const useReview = (hostId: string, taskId: string): Review => useAtomValue(reviewAtom(hostId, taskId))

const newId = () => `${nowMillis().toString(36)}${Array.from(crypto.getRandomValues(new Uint32Array(1)), (n) => n.toString(36)).join("")}`
const sameSpot = (a: CommentLines, b: CommentLines) => a.where === b.where && a.path === b.path && a.at.side === b.at.side && a.at.line === b.at.line

export function openDraft(hostId: string, taskId: string, lines: CommentLines): string {
  const open = getReview(hostId, taskId).drafts.find((d) => !d.of && sameSpot(d, lines))
  if (open) {
    if (open.lines.join("\n") !== lines.lines.join("\n") || open.start !== lines.start || open.side !== lines.side)
      update(hostId, taskId, (r) => ({ ...r, drafts: r.drafts.map((d) => (d.id === open.id ? { ...d, ...lines } : d)) }))
    return open.id
  }
  const id = newId()
  update(hostId, taskId, (r) => ({ ...r, drafts: [...r.drafts, { ...lines, id, note: "" }] }))
  return id
}

export function editComment(hostId: string, taskId: string, commentId: string): string | null {
  const r = getReview(hostId, taskId)
  const open = r.drafts.find((d) => d.of === commentId)
  if (open) return open.id
  const c = r.comments.find((x) => x.id === commentId)
  if (!c) return null
  const id = newId()
  update(hostId, taskId, (rv) => ({ ...rv, drafts: [...rv.drafts, { ...c, id, of: c.id }] }))
  return id
}

export const setDraftNote = (hostId: string, taskId: string, id: string, note: string) =>
  update(hostId, taskId, (r) => ({ ...r, drafts: r.drafts.map((d) => (d.id === id ? { ...d, note } : d)) }))

export const dropDraft = (hostId: string, taskId: string, id: string) => update(hostId, taskId, (r) => ({ ...r, drafts: r.drafts.filter((d) => d.id !== id) }))

export function saveDraft(hostId: string, taskId: string, id: string): boolean {
  const d = getReview(hostId, taskId).drafts.find((x) => x.id === id)
  if (!d || !d.note.trim()) return false
  const { of, ...rest } = d
  const c: LineComment = { ...rest, id: of ?? d.id, note: d.note.trim() }
  update(hostId, taskId, (r) => ({
    drafts: r.drafts.filter((x) => x.id !== id),
    comments: of && r.comments.some((x) => x.id === of) ? r.comments.map((x) => (x.id === of ? c : x)) : [...r.comments, c],
  }))
  return true
}

export const removeComments = (hostId: string, taskId: string, ids: ReadonlyArray<string>) =>
  ids.length > 0 &&
  update(hostId, taskId, (r) => ({ comments: r.comments.filter((c) => !ids.includes(c.id)), drafts: r.drafts.filter((d) => !d.of || !ids.includes(d.of)) }))

export const clearReview = (hostId: string, taskId: string) => update(hostId, taskId, () => ({ comments: [], drafts: [] }))

export function commentLines(file: FileDiff, source: CommentSource, picked: LinePos[]): CommentLines | null {
  const lines: string[] = []
  const nums: Record<Side, number[]> = { old: [], new: [] }
  let last: { side: Side; line: number } | null = null
  let hunk = -1
  for (const p of picked) {
    const h = file.hunks[p.hunk]
    const l = h?.lines[p.line]
    if (!l) continue
    if (hunk >= 0 && p.hunk !== hunk) lines.push(`@@ -${h.oldStart},${h.oldCount} +${h.newStart},${h.newCount} @@${h.heading}`)
    hunk = p.hunk
    lines.push(l.kind + l.text)
    if (l.noEol) lines.push("\\ No newline at end of file")
    if (l.old !== undefined && l.kind !== "+") nums.old.push(l.old)
    if (l.new !== undefined && l.kind !== "-") nums.new.push(l.new)
    last = l.kind === "-" ? { side: "old", line: l.old ?? 0 } : { side: "new", line: l.new ?? 0 }
  }
  if (!last) return null
  const side: Side = nums.new.length ? "new" : "old"
  return { where: source.key, source: source.label, path: file.path, side, start: Math.min(...nums[side]), end: Math.max(...nums[side]), at: last, lines }
}

export function lineRange(c: Pick<CommentLines, "side" | "start" | "end">): string {
  const n = c.start === c.end ? `line ${c.start}` : `lines ${c.start}–${c.end}`
  return c.side === "old" ? `removed ${n}` : n
}

export const isUnder = (c: CommentLines, where: string, path: string, line: { kind: string; old?: number; new?: number }) =>
  c.where === where && c.path === path && (c.at.side === "old" ? line.kind === "-" && line.old === c.at.line : line.kind !== "-" && line.new === c.at.line)

export function reviewMessage(comments: ReadonlyArray<LineComment>): string {
  if (!comments.length) return ""
  const parts = comments.map((c) => {
    const ticks = "`".repeat(Math.max(3, ...c.lines.map((l) => (l.match(/`+/g) ?? []).reduce((a, m) => Math.max(a, m.length + 1), 0))))
    return `**${c.path}**, ${lineRange(c)} (${c.source}):\n${ticks}diff\n${c.lines.join("\n")}\n${ticks}\n${c.note.trim()}`
  })
  return `${comments.length === 1 ? "A comment" : `${comments.length} comments`} on the diff:\n\n${parts.join("\n\n")}`
}

export const withComments = (text: string, comments: ReadonlyArray<LineComment>) => [text.trim(), reviewMessage(comments)].filter(Boolean).join("\n\n")

export const sendComments = (task: { host_id: string; id: string }, comments: ReadonlyArray<LineComment>) =>
  mutate("tasks.send", task.host_id, { id: TaskId.make(task.id), text: reviewMessage(comments) }).pipe(
    Effect.tap(() =>
      Effect.sync(() =>
        removeComments(
          task.host_id,
          task.id,
          comments.map((c) => c.id),
        ),
      ),
    ),
  )
