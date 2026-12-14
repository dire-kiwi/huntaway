import { Option, Predicate, Schema } from "effect"
import { Timestamp } from "@huntaway/contracts"
import type { BackgroundItem, BackgroundWork, RunId } from "@huntaway/contracts"

export interface BackgroundTask {
  readonly id: string | null
  readonly type: string | null
  readonly description: string | null
  readonly since: string | null
  readonly command?: string | null | undefined
  readonly tool?: string | null | undefined
}

export interface BackgroundEnded {
  readonly ended: ReadonlyArray<string | null>
  readonly taken: ReadonlyArray<string>
}

export type BackgroundCalls = Readonly<Record<string, { readonly tool: string; readonly command: string | null }>>

const parseJson = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))
const json = (text: string | null): unknown => (text === null ? undefined : Option.getOrUndefined(parseJson(text)))
const str = (v: unknown): string | null => (typeof v === "string" ? v : null)
const field = (v: unknown, key: string): unknown => (Predicate.isObject(v) ? Object.getOwnPropertyDescriptor(v, key)?.value : undefined)
const decodeTimestamp = Schema.decodeUnknownOption(Timestamp)

export const parseBackground = (text: string | null): ReadonlyArray<BackgroundTask> => {
  if (text === null) return []
  const list = json(text)
  if (Array.isArray(list)) {
    return list.map((t): BackgroundTask =>
      Predicate.isObject(t)
        ? {
            id: str(field(t, "id")),
            type: str(field(t, "type")),
            description: str(field(t, "description")),
            since: str(field(t, "since")),
            command: str(field(t, "command")),
            tool: str(field(t, "tool")),
          }
        : { id: str(t), type: null, description: null, since: null },
    )
  }
  const n = Number.parseInt(text, 10)
  return Number.isFinite(n) && n > 0 ? Array.from({ length: n }, (): BackgroundTask => ({ id: null, type: null, description: null, since: null })) : []
}

export const parseIds = (text: string | null): ReadonlyArray<string> => {
  const v = json(text)
  return Array.isArray(v) ? v.filter((id): id is string => typeof id === "string") : []
}

export const parseKilled = (text: string | null): ReadonlyArray<BackgroundTask> => {
  const v = json(text)
  return Array.isArray(v) ? parseBackground(text).filter((_, i) => Predicate.isObject(v[i])) : []
}

export const parseEnded = (text: string | null): BackgroundEnded | null => {
  if (text === null) return null
  const v = json(text)
  const ended = field(v, "ended")
  const taken = field(v, "taken")
  return Array.isArray(ended) && Array.isArray(taken)
    ? { ended: ended.map(str), taken: taken.filter((id): id is string => typeof id === "string") }
    : { ended: [null], taken: [] }
}

export const parseCalls = (text: string | null): BackgroundCalls => {
  const v = json(text)
  if (!Predicate.isObject(v) || Array.isArray(v)) return {}
  const out: Record<string, { readonly tool: string; readonly command: string | null }> = {}
  for (const [id, call] of Object.entries(v)) {
    const tool = str(field(call, "tool"))
    if (tool !== null) out[id] = { tool, command: str(field(call, "command")) }
  }
  return out
}

export const notTakenIn = (e: BackgroundEnded): ReadonlyArray<string | null> => e.ended.filter((id) => id === null || !e.taken.includes(id))
export const holds = (t: BackgroundTask, waited: ReadonlyArray<string>): boolean => t.type !== "local_bash" || (t.id !== null && waited.includes(t.id))
export const kindOf = (t: BackgroundTask): BackgroundItem["kind"] =>
  t.type === "local_bash" ? "shell" : t.type === "local_agent" || t.type === "remote_agent" || t.type === "in_process_teammate" ? "subagent" : "other"

export const workOf = (
  run: RunId,
  list: ReadonlyArray<BackgroundTask>,
  waited: ReadonlyArray<string>,
  facts: { readonly betweenTurns: boolean; readonly live: boolean; readonly sent: boolean },
): BackgroundWork | null =>
  list.length === 0
    ? null
    : {
        run_id: run,
        idle: facts.betweenTurns && facts.live && !facts.sent && !list.some((t) => holds(t, waited)),
        tasks: list.map((t) => ({
          id: t.id,
          kind: kindOf(t),
          description: t.description ?? t.command ?? null,
          command: t.command ?? null,
          since: Option.getOrNull(decodeTimestamp(t.since)),
          waited: t.id !== null && waited.includes(t.id),
        })),
      }

export const listed = (before: ReadonlyArray<BackgroundTask>, tasks: ReadonlyArray<unknown>, now: string): ReadonlyArray<BackgroundTask> =>
  tasks.map((t): BackgroundTask => {
    const id = str(field(t, "task_id"))
    const old = id === null ? undefined : before.find((b) => b.id === id)
    return {
      id,
      type: str(field(t, "task_type")) ?? old?.type ?? null,
      description: str(field(t, "description")) ?? old?.description ?? null,
      since: old?.since ?? now,
      command: old?.command ?? null,
      tool: old?.tool ?? null,
    }
  })

export const NOTE_ITEMS = 10
const NOTE_LABEL = 160

export const labelOf = (t: BackgroundTask): string => {
  const what =
    t.command != null && t.description !== null && t.command !== t.description
      ? `${t.command} (${t.description})`
      : (t.command ?? t.description ?? "(no description)")
  const one = what.replace(/\s+/gu, " ").trim()
  return one.length > NOTE_LABEL ? `${one.slice(0, NOTE_LABEL - 1)}…` : one
}

export const lostAtEnd = (
  killed: ReadonlyArray<BackgroundTask>,
  left: ReadonlyArray<BackgroundTask>,
  detached: ReadonlyArray<BackgroundTask> = [],
): ReadonlyArray<BackgroundTask> =>
  [...killed, ...left.filter((t) => t.id === null || !killed.some((k) => k.id === t.id))].filter(
    (t) => t.id === null || killed.some((k) => k.id === t.id) || !detached.some((d) => d.id === t.id),
  )

export const leftAtEnd = (killed: ReadonlyArray<BackgroundTask>, detached: ReadonlyArray<BackgroundTask>): ReadonlyArray<BackgroundTask> =>
  detached.filter((d) => !killed.some((k) => k.id === d.id))

const SERVER_WORDS = new Set(["dev", "serve", "server", "preview", "storybook", "runserver", "http.server"])
const PACKAGE_MANAGERS = new Set(["npm", "pnpm", "yarn", "bun"])
const START_TOOLS = new Set(["expo", "next", "react-native"])
const LAUNCHERS = new Set(["exec", "nohup", "setsid", "env", "command"])
const WAITED_WORDS = new Set([
  "test",
  "tests",
  "build",
  "check",
  "typecheck",
  "lint",
  "install",
  "ci",
  "cargo",
  "make",
  "pytest",
  "jest",
  "vitest",
  "mocha",
  "tsc",
  "e2e",
  "gradle",
  "gradlew",
])
const WAITED_COMMANDS = new Set(["timeout", "until", "while", "for", "sleep", "wait"])
const SETUP_COMMANDS = new Set(["cd", "pushd", "export", "source", ".", "echo", "printf"])
const INTERPRETERS = new Set(["node", "tsx", "bun", "deno", "bash", "sh", "zsh", "python", "python3"])

const baseName = (w: string): string => w.slice(w.lastIndexOf("/") + 1)
const waitedName = (w: string): boolean => {
  const name = baseName(w).replace(/\.[a-z0-9]+$/u, "")
  return !/[-_]server$/u.test(name) && name.split(/[-_.]/u).some((part) => WAITED_WORDS.has(part) || WAITED_COMMANDS.has(part))
}

const commandKind = (command: string | null | undefined): "server" | "waited" | null => {
  if (command === null || command === undefined || command === "") return null
  const text = command.replace(/\d*(?:&>>?|>>?\|?|<)&?\s*(?:"[^"]*"|'[^']*'|[^\s;&|]+)/gu, " ")
  let server = false
  for (const segment of text.split(/&&|\|\||[;|&\n()]/u)) {
    const words = segment
      .trim()
      .split(/\s+/u)
      .map((w) => w.replace(/^["']+|["']+$/gu, ""))
      .filter((w) => w !== "")
    while (words.length > 0 && (/^[A-Za-z_]\w*=/u.test(words[0] ?? "") || LAUNCHERS.has(words[0] ?? ""))) words.shift()
    const first = words[0]
    if (first === undefined || SETUP_COMMANDS.has(first)) continue
    if (WAITED_COMMANDS.has(first.toLowerCase())) return "waited"
    const script = INTERPRETERS.has(baseName(first.toLowerCase())) ? words.findIndex((w, i) => i > 0 && !w.startsWith("-")) : -1
    for (let i = 0; i < words.length; i++) {
      const raw = (words[i] ?? "").toLowerCase()
      if ((i === 0 || i === script || (i === 1 && raw.includes("-") && !raw.startsWith("-") && !raw.includes("/"))) && waitedName(raw)) return "waited"
      if (raw.includes("/") && i > 0) continue
      const w = baseName(raw)
      const head = w.split(":")[0] ?? w
      if (WAITED_WORDS.has(head) || WAITED_WORDS.has(w)) return "waited"
      if (SERVER_WORDS.has(w) || (w.includes(":") && SERVER_WORDS.has(head)) || /[-_]server$/u.test(w)) server = true
      if (w === "vite" && words[i + 1] !== "build") server = true
      const prev = words[i - 1] === "run" ? words[i - 2] : words[i - 1]
      const before = prev === undefined ? undefined : baseName(prev.toLowerCase())
      if (w === "start" && before !== undefined && (PACKAGE_MANAGERS.has(before) || START_TOOLS.has(before))) server = true
    }
  }
  return server ? "server" : null
}

export const mayOutliveTurn = (command: string | null | undefined, description?: string | null): boolean =>
  (commandKind(command) ?? commandKind(description)) !== "waited"

export const detachable = (list: ReadonlyArray<BackgroundTask>, waited: ReadonlyArray<string>): boolean =>
  list.length > 0 &&
  list.every((t) => t.id !== null && t.type === "local_bash" && t.tool === "Bash" && mayOutliveTurn(t.command, t.description) && !holds(t, waited))

export const addKilled = (before: ReadonlyArray<BackgroundTask>, tasks: ReadonlyArray<BackgroundTask>): ReadonlyArray<BackgroundTask> => [
  ...before,
  ...tasks.filter((t) => t.id === null || !before.some((b) => b.id === t.id)),
]
