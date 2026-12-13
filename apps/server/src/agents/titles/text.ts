import { HashMap, Option } from "effect"
import type { Steer } from "@huntaway/contracts"

export const MAX_WORDS = 10
export const MESSAGE_CHARS = 1500
export const AGENT_CHARS = 300
export const DESCRIPTION_CHARS = 3000
export const MESSAGES = 30

const ATTACHED = "Attached files:"
const chars = (s: string) => Array.from(s)

const lines = (s: string): Array<string> => {
  if (s === "") return []
  const out = s.split("\n").map((l) => (l.endsWith("\r") ? l.slice(0, -1) : l))
  if (s.endsWith("\n")) out.pop()
  return out
}

export const head = (s: string, n: number): string => {
  const cs = chars(s)
  return cs.length > n ? `${cs.slice(0, n).join("")}…` : s
}

const tail = (s: string, n: number): string => {
  const cs = chars(s)
  return cs.length <= n ? s : `…${cs.slice(cs.length - n).join("")}`
}

export const clean = (s: string): string => {
  let line =
    lines(s)
      .map((l) => l.trim())
      .find((l) => l !== "") ?? ""
  line = line.replace(/^#+/, "").trim()
  if (line.startsWith("Title:")) line = line.slice(6)
  line = line
    .trim()
    .replace(/^["'`*“”]+|["'`*“”]+$/gu, "")
    .replace(/[.!:;]+$/, "")
    .trim()
  return chars(line).slice(0, 120).join("")
}

const wordsOf = (s: string): string =>
  s
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .trim()

const KEEP_FILLER = new Set(
  "keep keeping kept the task s title current existing same original present its it this as is unchanged no change changes changed needed still fits fine applies accurate stays remains nothing needs ok good".split(
    " ",
  ),
)
const KEEP_SAYS = /^(?:keep|keeping|kept|unchanged|change|changes|changed|fits|fine|applies|accurate|stays|remains)$/u

export const isKeep = (reply: string, current: string): boolean => {
  if (/^KEEP(?![\p{L}\p{N}])/u.test(reply.trim())) return true
  let r = ` ${wordsOf(reply)} `
  const t = wordsOf(current)
  if (t !== "") r = r.replace(` ${t} `, " ")
  const words = r.split(" ").filter((w) => w !== "")
  return words.length > 0 && words.every((w) => KEEP_FILLER.has(w)) && words.some((w) => KEEP_SAYS.test(w))
}

export const newTitle = (reply: string, current: string): string | null => {
  const words = reply.split(/\s+/u).filter((w) => w !== "").length
  return !isKeep(reply, current) && words >= 1 && words <= MAX_WORDS ? reply : null
}

export const worthAsking = (text: string): boolean => {
  let attached = false
  return lines(text)
    .map((l) => l.trim())
    .some((line) => {
      attached = line === ATTACHED || (attached && line.startsWith("- "))
      return !attached && line.split(/\s+/u).some((w) => w !== "" && !w.startsWith("http://") && !w.startsWith("https://"))
    })
}

export interface RefreshTask {
  readonly title: string
  readonly description: string
  readonly steering: ReadonlyArray<Pick<Steer, "text" | "from_agent">>
  readonly queued_user_text: string | null
}

export const refreshInput = (task: RefreshTask, replies: ReadonlyArray<readonly [string | null, string]>, since: string | null, earlier: number): string => {
  const all: Array<readonly [string | null, string]> = replies.map(([said, text]) => [said ?? null, text] as const)
  const pending: Array<string> = task.steering.filter((s) => !s.from_agent).map((s) => s.text)
  if (task.queued_user_text !== null) pending.push(task.queued_user_text)
  let saidSince = since
  for (const text of pending.filter((t) => t.trim() !== "")) {
    all.push([saidSince, text])
    saidSince = null
  }
  const messages: Array<readonly [string | null, string]> = []
  for (const m of all) {
    const prev = messages[messages.length - 1]
    if (prev !== undefined && m[0] === null && prev[1].trim() === m[1].trim()) continue
    messages.push(m)
  }
  let out = `<title>${task.title.trim()}</title>\n\n<task>\n${head(task.description.trim(), DESCRIPTION_CHARS)}\n</task>\n`
  const skip = Math.max(0, messages.length - MESSAGES)
  if (skip + earlier > 0) out += `\n(${skip + earlier} earlier messages left out)\n`
  for (const [said, text] of messages.slice(skip)) {
    out += "\n<message>\n"
    const s = said?.trim() ?? ""
    if (s !== "") out += `<agent>${tail(s, AGENT_CHARS)}</agent>\n`
    out += `${head(text.trim(), MESSAGE_CHARS)}\n</message>\n`
  }
  return out
}

export interface Refreshes {
  readonly next: number
  readonly latest: HashMap.HashMap<string, number>
}

export const noRefreshes: Refreshes = { next: 1, latest: HashMap.empty() }

export const beginRefresh = (state: Refreshes, task: string): readonly [number, Refreshes] => [
  state.next,
  { next: state.next + 1, latest: HashMap.set(state.latest, task, state.next) },
]

export const endRefresh = (state: Refreshes, task: string, id: number): readonly [boolean, Refreshes] => {
  const latest = HashMap.get(state.latest, task)
  const is = Option.isSome(latest) && latest.value === id
  return [is, is ? { next: state.next, latest: HashMap.remove(state.latest, task) } : state]
}
