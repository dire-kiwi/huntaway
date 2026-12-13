import type { Task } from "@huntaway/contracts"
import { stackedBelow } from "../../tasks/lanes.ts"
import type { Rows } from "../../tasks/lanes.ts"
import { clean, head } from "../titles/text.ts"

export const DESCRIPTION_CHARS = 1000
export const LEVELS = 30
export const MAX_WORDS = 12
export const MAX_DESCRIPTION = 400

export const stackInput = (rows: Rows, levels: ReadonlyArray<Task>): string => {
  const index = new Map<string, number>(levels.map((t, i) => [t.id, i + 1]))
  let out = "<stack>\n"
  if (levels.length > LEVELS) out += `(${levels.length - LEVELS} later tasks left out)\n`
  levels.slice(0, LEVELS).forEach((t, i) => {
    const after = i > 0 ? (index.get(stackedBelow(rows, t)?.id ?? "") ?? null) : null
    out += `<task n="${i + 1}"${after !== null && after !== i ? ` lands_after="${after}"` : ""}>\n<title>${t.title.trim()}</title>\n`
    const d = t.description.trim()
    if (d !== "") out += `<description>\n${head(d, DESCRIPTION_CHARS)}\n</description>\n`
    out += "</task>\n"
  })
  return `${out}</stack>`
}

const label = (l: string, name: string): string | null => new RegExp(`^[*#\\s]*${name}[*\\s]*:[*\\s]*(.*)$`, "i").exec(l)?.[1] ?? null

export const parseStackReply = (reply: string): { readonly title: string; readonly description: string | null } | null => {
  const lines = reply
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l !== "")
  const t = Math.max(
    0,
    lines.findIndex((l) => label(l, "title") !== null),
  )
  const d = lines.findIndex((l) => label(l, "description") !== null)
  const titleLine = label(lines[t] ?? "", "title") ?? lines[t] ?? ""
  const rest = d >= 0 ? [label(lines[d] ?? "", "description") ?? "", ...lines.slice(d + 1).filter((_, i) => d + 1 + i !== t)] : lines.filter((_, i) => i !== t)
  const name = clean(titleLine)
  const words = name.split(/\s+/u).filter((w) => w !== "").length
  if (words < 1 || words > MAX_WORDS) return null
  const description = head(
    rest
      .join(" ")
      .replace(/[*`#]+/g, "")
      .replace(/\s+/gu, " ")
      .trim()
      .replace(/^["“]+|["”]+$/gu, ""),
    MAX_DESCRIPTION,
  )
  return { title: name, description: description === "" ? null : description }
}
