import type { SkillId } from "@huntaway/contracts"
import type { SkillRow } from "./effective.ts"
import type { Found } from "./files.ts"

export interface SourcePlan {
  readonly notes: ReadonlyArray<string>
  readonly remove: ReadonlyArray<SkillId>
  readonly rename: ReadonlyArray<SkillId>
  readonly update: ReadonlyArray<{ readonly id: SkillId; readonly found: Found }>
  readonly insert: ReadonlyArray<Found>
  readonly forget: ReadonlyArray<string>
}

export const renaming = (id: string): string => `\u0000renaming ${id}`

export const planSource = (
  existing: ReadonlyArray<SkillRow>,
  found: ReadonlyArray<Found>,
  notesIn: ReadonlyArray<string>,
  taken: (name: string) => boolean,
): SourcePlan => {
  const notes = [...notesIn]
  const matched: Array<SkillRow | null> = found.map(
    (f) => existing.find((s) => s.source_path === f.path) ?? existing.find((s) => s.name === f.name && !found.some((o) => s.source_path === o.path)) ?? null,
  )
  const keep = found.map((f) => {
    if (!taken(f.name)) return true
    notes.push(`${f.path === "" ? "the repository's root" : f.path}: a skill named ${f.name} is already on this host`)
    return false
  })
  const gone = existing.filter((s) => !found.some((_, i) => keep[i] === true && matched[i]?.id === s.id))
  const rename: Array<SkillRow> = []
  const update: Array<{ readonly id: SkillId; readonly found: Found }> = []
  const insert: Array<Found> = []
  found.forEach((f, i) => {
    if (keep[i] !== true) return
    const m = matched[i] ?? null
    if (m === null) insert.push(f)
    else {
      if (m.name !== f.name) rename.push(m)
      update.push({ id: m.id, found: f })
    }
  })
  return {
    notes,
    remove: gone.map((s) => s.id),
    rename: rename.map((s) => s.id),
    update,
    insert,
    forget: [...gone.map((s) => s.name), ...rename.map((s) => s.name)],
  }
}
