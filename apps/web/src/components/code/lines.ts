import { occurrences } from "@huntaway/shared"
import type { Run } from "../changes/highlight"

export interface Piece {
  readonly text: string
  readonly style: number
  readonly mark: boolean
  readonly at: number
}

export function pieces(text: string, runs: ReadonlyArray<Run> | undefined, name: string | null): Array<Piece> {
  const marks = name ? occurrences(text, name).map((s): [number, number] => [s, s + name.length]) : []
  const cuts = new Set<number>([text.length])
  const styleAt: Array<[start: number, style: number]> = []
  let at = 0
  for (const [n, s] of runs ?? []) {
    styleAt.push([at, s])
    cuts.add((at += n))
  }
  for (const [s, e] of marks) cuts.add(s).add(e)
  const ends = [...cuts].filter((c) => c > 0 && c <= text.length).toSorted((a, b) => a - b)
  const out: Array<Piece> = []
  let [start, r] = [0, 0]
  for (const e of ends) {
    while (r + 1 < styleAt.length && (styleAt[r + 1]?.[0] ?? Infinity) <= start) r++
    const style = start < at ? (styleAt[r]?.[1] ?? 0) : 0
    out.push({ text: text.slice(start, e), style, mark: marks.some(([s, me]) => start >= s && e <= me), at: start })
    start = e
  }
  return out
}

export function splitLines(text: string): Array<string> {
  const lines = text.split("\n")
  if (lines.length > 1 && lines.at(-1) === "") lines.pop()
  return lines.map((l) => (l.endsWith("\r") ? l.slice(0, -1) : l))
}
