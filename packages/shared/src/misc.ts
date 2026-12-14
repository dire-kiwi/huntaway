declare const URL: {
  canParse(url: string): boolean
  new (url: string): { readonly href: string; readonly protocol: string }
}
declare const TextEncoder: new () => { encode(text: string): Uint8Array<ArrayBuffer> }
declare const TextDecoder: new () => { decode(bytes: Uint8Array): string }

// --- ACP command line ---

export const DEFAULT_ACP_PROGRAM = "agy"
export const DEFAULT_ACP_ARGS: ReadonlyArray<string> = ["acp"]

export const commandWords = (line: string): ReadonlyArray<string> => {
  const out: Array<string> = []
  let word = ""
  let inWord = false
  let quote: "'" | '"' | null = null
  let escaped = false
  for (const c of line) {
    if (escaped) {
      word += c
      escaped = false
    } else if (c === "\\" && quote !== "'") {
      escaped = true
      inWord = true
    } else if (quote !== null) {
      if (c === quote) quote = null
      else word += c
    } else if (c === "'" || c === '"') {
      quote = c
      inWord = true
    } else if (/\s/u.test(c)) {
      if (inWord) out.push(word)
      word = ""
      inWord = false
    } else {
      word += c
      inWord = true
    }
  }
  if (inWord) out.push(word)
  return out
}

export const commandLine = (command: string | null | undefined): { readonly program: string; readonly args: ReadonlyArray<string> } => {
  const [program, ...args] = commandWords(command ?? "")
  return program === undefined ? { program: DEFAULT_ACP_PROGRAM, args: DEFAULT_ACP_ARGS } : { program, args }
}

export const isAntigravity = (config: { readonly agent?: string | undefined; readonly command?: string | null | undefined }): boolean =>
  config.agent === "acp" && ["agy", "antigravity"].includes(commandLine(config.command).program.split("/").at(-1) ?? "")

// --- Project keys ---

export const asciiLower = (s: string): string => s.replace(/[A-Z]/g, (c) => c.toLowerCase())

export interface KeyedProject {
  readonly id: string
  readonly name: string
  readonly key: string
  readonly former_keys: ReadonlyArray<string>
}

export const RESERVED: Readonly<Record<string, string>> = { G: "group tasks", S: "scratch tasks", A: "the assistant" }

export const deriveKey = (name: string): string => {
  const words = name.split(/[^A-Za-z0-9]/).filter(Boolean)
  const key =
    words.length >= 2
      ? words
          .slice(0, 3)
          .map((w) => w.charAt(0))
          .join("")
      : (words[0] ?? "").slice(0, 3)
  return key.toUpperCase() || "T"
}

export const keyOwner = <P extends KeyedProject>(projects: ReadonlyArray<P>, projectId: string | null, key: string): P | undefined => {
  const k = asciiLower(key)
  return projects.find((p) => p.id !== projectId && (asciiLower(p.key) === k || p.former_keys.some((f) => asciiLower(f) === k)))
}

export const newProjectKey = (projects: ReadonlyArray<KeyedProject>, name: string): string => {
  const derived = deriveKey(name)
  const base = derived in RESERVED ? `${derived}P` : derived
  for (let n = 1; ; n++) {
    const key = n === 1 ? base : `${base}${n}`
    if (keyOwner(projects, null, key) === undefined) return key
  }
}

export const normalizeKey = (key: string): string => key.trim().toUpperCase()

export const formerKeysAfter = (before: Pick<KeyedProject, "key" | "former_keys">, key: string): Array<string> => [
  ...before.former_keys.filter((k) => k !== key && k !== before.key),
  before.key,
]

// --- Board & Settings MCP tools ---

export const SETTINGS_SERVER = "settings"

export const SETTINGS_TOOLS: ReadonlyArray<string> = (
  "get_host_settings update_host_settings list_profiles update_profile get_approval_rules set_approval_rules " +
  "list_projects get_project update_project create_project get_agent_tools update_project_agent_tools set_agent_tool_switch " +
  "add_skill update_skill remove_skill add_mcp_server update_mcp_server remove_mcp_server"
).split(" ")

export const BOARD_TOOLS: ReadonlyArray<string> = (
  "request_user_input finish_work request_connection track_work untrack_work list_tracked_work wait background_wait " +
  "list_projects list_tasks get_task get_task_field create_task update_task delete_task list_pens create_pen update_pen delete_pen " +
  "send_to_task suggest_task_actions a2ui_rules a2ui_check get_project " +
  "list_automations create_automation update_automation delete_automation run_automation " +
  "list_workflows create_workflow update_workflow delete_workflow run_workflow submit_review " +
  "learning_get learning_set quiz_ask quiz_prepare quiz_hint quiz_mark learning_finish guide_publish guide_answer html_preview html_render"
).split(" ")

export type ToolAudience = "review" | "learning" | "assistant" | "thread"

export const audienceOf = (task: { readonly kind: string; readonly task_type: string | null }): ToolAudience =>
  task.kind === "review"
    ? "review"
    : task.task_type === "learning"
      ? "learning"
      : task.task_type === "assistant" || task.task_type === "routine"
        ? "assistant"
        : "thread"

export const recordedAudience = (settings: {
  readonly review: boolean
  readonly learning?: boolean | undefined
  readonly assistant?: boolean | undefined
}): ToolAudience => (settings.review ? "review" : settings.learning === true ? "learning" : settings.assistant === true ? "assistant" : "thread")

// --- Browser URL ---

export function browserUrl(input: string): string | null {
  const s = input.trim()
  if (!s || /\s/.test(s)) return null
  let full = s
  if (/^:?\d{1,5}(\/|$)/.test(s)) full = `http://localhost:${s.replace(/^:/, "")}${s.includes("/") ? "" : "/"}`
  else if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(s)) {
    if (/^[a-z][a-z0-9+.-]*:(?!\d)/i.test(s)) return null
    const local = /^(localhost|127\.|0\.0\.0\.0|\[::1\]|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|[^/:]+\.local(:|\/|$))/i.test(s)
    full = `${local ? "http" : "https"}://${s}`
  }
  if (!URL.canParse(full)) return null
  const url = new URL(full)
  return url.protocol === "http:" || url.protocol === "https:" ? url.href : null
}

// --- Frame CSP ---

const FRAME_CDNS = "https://cdnjs.cloudflare.com https://cdn.jsdelivr.net https://unpkg.com"

export const FRAME_CSP = [
  "default-src 'none'",
  `script-src 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' data: blob: ${FRAME_CDNS}`,
  `style-src 'unsafe-inline' data: ${FRAME_CDNS} https://fonts.googleapis.com`,
  `font-src data: ${FRAME_CDNS} https://fonts.gstatic.com`,
  "img-src data: blob:",
  "media-src data: blob:",
  "connect-src data: blob:",
  "worker-src data: blob:",
  "frame-src 'none'",
  "form-action 'none'",
  "base-uri 'none'",
  "require-trusted-types-for 'script'",
].join("; ")

// --- Images ---

export const IMAGES_SERVER = "images"
export const GENERATE_IMAGE_TOOL = "generate_image"
export const EDIT_IMAGE_TOOL = "edit_image"

const KEPT_IMAGE = /attachments[/\\]([0-9A-Fa-f]{32})[/\\]([A-Za-z0-9._-]+\.(?:png|jpg|webp|gif))/

export const generatedImage = (answer: string): { readonly id: string; readonly name: string } | null => {
  const m = KEPT_IMAGE.exec(answer)
  return m?.[1] !== undefined && m[2] !== undefined ? { id: m[1], name: m[2] } : null
}

// --- Output styles ---

export const BUILT_IN_OUTPUT_STYLES: ReadonlyArray<{ readonly name: string; readonly description: string }> = [
  { name: "default", description: "Claude Code's own: completes coding tasks efficiently" },
  { name: "Proactive", description: "Claude executes immediately, minimizes interruptions, and prefers action over planning" },
  { name: "Concise", description: "Claude responds tersely, leading with results and skipping preamble and narration" },
  { name: "Explanatory", description: "Claude explains its implementation choices and codebase patterns" },
  { name: "Learning", description: "Claude pauses and asks you to write small pieces of code for hands-on practice" },
]

// --- Desktop pane chunking ---

export const PANE_PART = 1024 * 1024
export const PANE_MAX_PARTS = 100

export function paneParts(text: string): ReadonlyArray<string | Uint8Array<ArrayBuffer>> | null {
  if (text.length <= PANE_PART) return [text]
  const bytes = new TextEncoder().encode(text)
  const n = Math.ceil(bytes.byteLength / PANE_PART)
  if (n > PANE_MAX_PARTS) return null
  const parts: Array<string | Uint8Array<ArrayBuffer>> = [`{"parts":${n}}`]
  for (let i = 0; i < n; i++) parts.push(bytes.subarray(i * PANE_PART, (i + 1) * PANE_PART))
  return parts
}

const HEADER = /^\{"parts":(\d{1,3})\}$/u

export class PaneJoin {
  private left = 0
  private parts: Array<Uint8Array> = []

  push(frame: string | Uint8Array): string | undefined {
    if (typeof frame === "string") {
      const n = Number(HEADER.exec(frame)?.[1] ?? 0)
      this.parts = []
      if (n >= 1 && n <= PANE_MAX_PARTS) {
        this.left = n
        return undefined
      }
      this.left = 0
      return frame
    }
    if (this.left === 0) return new TextDecoder().decode(frame)
    this.parts.push(frame)
    if (--this.left > 0) return undefined
    const whole = new Uint8Array(this.parts.reduce((n, p) => n + p.byteLength, 0))
    let at = 0
    for (const p of this.parts) {
      whole.set(p, at)
      at += p.byteLength
    }
    this.parts = []
    return new TextDecoder().decode(whole)
  }
}
