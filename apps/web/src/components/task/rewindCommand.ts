import type { Turn } from "@huntaway/contracts"

export const isRewindCommand = (text: string): boolean => /^\s*\/rewind\s*$/.test(text)

export function rewindChoices(turns: ReadonlyArray<Turn>): Turn[] {
  const seen = new Set<number>()
  const out: Turn[] = []
  for (const t of turns) {
    if (t.message_id === null || seen.has(t.message_id)) continue
    seen.add(t.message_id)
    if (!t.stale) out.push(t)
  }
  return out.toReversed()
}
