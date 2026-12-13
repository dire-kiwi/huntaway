// Stand-in `cua-driver mcp` over stdio for tests.
import { existsSync, readFileSync } from "node:fs"
import { appendJson, emitRpc as send, isObject, onJsonLines } from "./lib.ts"
import type { Json } from "./lib.ts"

if (process.argv[2] !== "mcp") {
  process.stderr.write("fake-cua-driver: only `mcp` is faked\n")
  process.exit(2)
}

const dir = process.env["HUNTAWAY_FAKE_CUA_DIR"] ?? ""
const logFile = process.env["HUNTAWAY_FAKE_CUA_LOG"] ?? (dir ? `${dir}/calls.jsonl` : "")
const failing = () => {
  const own = process.env["HUNTAWAY_FAKE_CUA_FAIL"] ?? ""
  return own || !dir || !existsSync(`${dir}/fail`) ? own : readFileSync(`${dir}/fail`, "utf8").trim()
}

const S = { session: { type: "string" } }
const TOOLS: Record<string, Json> = {
  check_permissions: {},
  list_apps: {},
  list_windows: { pid: { type: "integer" }, app: { type: "string" }, on_screen_only: { type: "boolean" } },
  get_window_state: {
    ...S,
    pid: { type: "integer" },
    window_id: { type: "integer" },
    include_accessibility_tree: { type: "boolean" },
    include_screenshot: { type: "boolean" },
    display_only: { type: "boolean" },
    max_image_dimension: { type: "integer" },
    query: { type: "string" },
    since: { type: "string" },
  },
  get_desktop_state: S,
  zoom: { ...S, pid: { type: "integer" } },
  verify_state: { ...S, pid: { type: "integer" }, expect: { type: "array" } },
  run_steps: { ...S, steps: { type: "array" }, observe: {} },
  launch_app: { name: { type: "string" } },
  clipboard_read: { ...S, include_text: { type: "boolean" } },
  clipboard_write: { ...S, text: { type: "string" } },
}

let frame = 0
const SHADES = [
  "iVBORw0KGgoAAAANSUhEUgAAAKAAAABkCAIAAACO1KzYAAAAsUlEQVR42u3RAQkAAAgEsY9jJtMZ1Roig0twS/XocbEAsAALsAALsAALMGABFmABFmABFmDAAizAAizAAizAAgxYgAVYgAVYgAUYsAALsAALsAALMGABFmABFmABFmABBizAAizAAizAAgxYgAVYgAVYgAUYsAuABViABViABViAAQuwAAuwAAuwAAMWYAEWYAEWYAEWYMACLMACLMACLMCABViABViABViAAQuwAOteCwoU0Ru5sIrVAAAAAElFTkSuQmCC",
  "iVBORw0KGgoAAAANSUhEUgAAAKAAAABkCAIAAACO1KzYAAAAsUlEQVR42u3RAQkAAAgEsY9jJtMZ1Roig0twy3TpcbEAsAALsAALsAALMGABFmABFmABFmDAAizAAizAAizAAgxYgAVYgAVYgAUYsAALsAALsAALMGABFmABFmABFmABBizAAizAAizAAgxYgAVYgAVYgAUYsAuABViABViABViAAQuwAAuwAAuwAAMWYAEWYAEWYAEWYMACLMACLMACLMCABViABViABViAAQuwAOteC6V60RvvEKziAAAAAElFTkSuQmCC",
]
let clipboard = ""
const text = (t: string, structuredContent?: Json): Json => ({
  content: [{ type: "text", text: t }],
  ...(structuredContent === undefined ? {} : { structuredContent }),
})
const image = (): Json => ({ type: "image", data: SHADES[frame++ % SHADES.length] ?? "", mimeType: "image/png" })

const answer = (tool: string, args: Json): Json => {
  if (failing() === tool) return { content: [{ type: "text", text: `${tool} failed (FAKE_CUA_FAIL)` }], isError: true }
  switch (tool) {
    case "check_permissions":
      return text("accessibility: granted\nscreen_recording: granted")
    case "list_apps":
      return text("Fake Notes (pid 4242) running", { apps: [{ name: "Fake Notes", pid: 4242, running: true }] })
    case "list_windows":
      return text("[4242/7] Fake Notes — untitled", { windows: [{ pid: 4242, window_id: 7, app: "Fake Notes", title: "untitled", z_index: 1 }] })
    case "get_window_state": {
      const content: Array<Json> = []
      if (args["include_accessibility_tree"] !== false)
        content.push({ type: "text", text: 'snapshot s00000001\n[0] window "untitled"\n  [1] text "body"\n  [2] button "Save"' })
      if (args["include_screenshot"] === true) content.push(image())
      return { content, structuredContent: { snapshot_id: "s00000001", screenshot_width: 160, screenshot_height: 100 } }
    }
    case "get_desktop_state":
      return { content: [{ type: "text", text: "desktop" }, image()], structuredContent: { screenshot_width: 160, screenshot_height: 100 } }
    case "zoom":
      return { content: [image()] }
    case "verify_state":
      return text("satisfied", { result: "satisfied" })
    case "run_steps": {
      const steps = Array.isArray(args["steps"]) ? args["steps"] : []
      return text(`ran ${steps.length} steps\n~ [1] text "body" value="hi"`, { steps: steps.map(() => ({ ok: true })), failed_step: null })
    }
    case "launch_app":
      return text(`launched ${String(args["name"])}`, { pid: 5151, windows: [{ window_id: 9 }] })
    case "clipboard_read":
      return args["include_text"] === true
        ? text(clipboard, { supported: true, text: clipboard })
        : text("text/plain", { supported: true, types: ["text/plain"] })
    case "clipboard_write":
      clipboard = typeof args["text"] === "string" ? args["text"] : ""
      return text("ok")
    default:
      return { content: [{ type: "text", text: `Unknown tool: ${tool}` }], isError: true }
  }
}

onJsonLines((msg) => {
  if (msg["id"] === undefined) return
  const [id, params] = [msg["id"], isObject(msg["params"]) ? msg["params"] : {}]
  if (msg["method"] === "initialize")
    send({ id, result: { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "cua-driver", version: "0.0.0-fake" } } })
  else if (msg["method"] === "tools/list")
    send({ id, result: { tools: Object.entries(TOOLS).map(([name, properties]) => ({ name, inputSchema: { type: "object", properties } })) } })
  else if (msg["method"] === "tools/call") {
    const [name, args] = [typeof params["name"] === "string" ? params["name"] : "", isObject(params["arguments"]) ? params["arguments"] : {}]
    appendJson(logFile, { tool: name, args })
    send({ id, result: answer(name, args) })
  } else send({ id, error: { code: -32601, message: `method not found: ${String(msg["method"])}` } })
})
