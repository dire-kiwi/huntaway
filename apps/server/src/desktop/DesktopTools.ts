import { Clock, Effect, Option, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { threadKindOf } from "@huntaway/contracts"
import type { Task } from "@huntaway/contracts"
import { keyPrefix } from "../agents/prompts/context.ts"
import { localToolHandler, McpServers } from "../mcp/McpServers.ts"
import type { LocalCaller } from "../mcp/tool.ts"
import { contentTool, lookTool, opt, optBool, optInt, optStr, prettyJson, readonlyGuard, str } from "../mcp/toolHelpers.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Identity } from "../platform/Identity.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { CuaDriver } from "./CuaDriver.ts"
import type { DriverError } from "./CuaDriver.ts"
import { actSummary, forAgent, intOrNull, isRecord, quote, resultText, text } from "./cua.ts"
import type { CuaResult, DesktopContent } from "./cua.ts"
import { Desktop } from "./Desktop.ts"
import { DesktopClaims } from "./DesktopClaims.ts"
import { DesktopOpRepo } from "./DesktopOpRepo.ts"

const pid = Schema.Int.annotate({ description: "The app's process id (from `windows` or `apps`)." })
const windowId = Schema.Int.annotate({ description: "The window's id from `windows`. Omitted: the app's focused or largest window." })
const opId = str("Your name for this action, unique in this task, so a retry after a lost answer doesn't run it twice.")
const Step = Schema.Struct({ tool: Schema.String, args: opt(Schema.Record(Schema.String, Schema.Unknown)) })

export const Health = lookTool(
  "health",
  "Whether the desktop can be used now: the driver, the session (Wayland or X11), a locked screen, and which task is using it.",
  {},
)
export const Apps = lookTool("apps", "Installed and running apps, with what `launch` takes to start them.", {})
export const Windows = lookTool("windows", "Open windows: pid, window_id, app, title, bounds, and how near the front they are (larger z_index is nearer).", {
  pid: optInt("Only this process's windows."),
  app: optStr("Only windows of apps whose name contains this."),
  on_screen_only: optBool(),
})
export const Read = lookTool(
  "read",
  'A window\'s accessibility tree, as rows `[N] role "label"`; act on row N with element_token `<snapshot_id>:N`. Start with `query` to get only matching rows (and their ancestors); `since: "latest"` returns only what changed since your last read of that window.',
  {
    pid,
    window_id: opt(windowId),
    query: optStr("Case-insensitive text to match rows against."),
    since: optStr('"latest", or a snapshot_id: only the rows that changed since.'),
    max_elements: optInt("Most nodes to walk (default 250)."),
    max_depth: optInt(),
    include_screenshot: optBool("Also return the window's image (default false: use `screen` to look)."),
  },
)
export const Screen = lookTool(
  "screen",
  "An image of a window (with pid), or of the whole desktop (without). Pixels in a window's image are what `act` steps' x, y mean for it.",
  { pid: optInt("The app's process id; omitted for the whole desktop."), window_id: opt(windowId) },
)
export const Zoom = lookTool(
  "zoom",
  "A region of a window's last image at full resolution, from x1,y1 (top left) to x2,y2 (bottom right), in that image's pixels.",
  {
    pid,
    window_id: opt(windowId),
    x1: Schema.Finite,
    y1: Schema.Finite,
    x2: Schema.Finite,
    y2: Schema.Finite,
  },
)
export const Verify = lookTool(
  "verify",
  'Check a window against what you expect, e.g. expect: [{"element": {"selector": {"label_contains": "Saved"}, "exists": true}}]. Answers satisfied, unsatisfied or unknown (with why).',
  { pid, window_id: opt(windowId), expect: Schema.Array(Schema.Record(Schema.String, Schema.Unknown)), include_screenshot: optBool() },
)
export const OpStatus = lookTool(
  "op_status",
  "What became of an `act`, `launch` or `clipboard` you gave an op_id: running, ok, failed, or interrupted (unknown: look before acting again).",
  { op_id: Schema.String },
)
export const Act = contentTool(
  "act",
  'Run steps on a window, in order, stopping at the first that fails, then report what changed. A step is {"tool": click | double_click | right_click | type_text | set_value | press_key | hotkey | scroll | drag | move_cursor, "args": {...}}, e.g. {"tool": "click", "args": {"element_token": "s0000002a:14"}}, {"tool": "type_text", "args": {"element_token": "s0000002a:15", "text": "hi"}}, {"tool": "press_key", "args": {"key": "return"}}, {"tool": "hotkey", "args": {"keys": ["ctrl", "s"]}}, or pixels: {"tool": "click", "args": {"x": 120, "y": 40}}. pid and window_id here apply to every step.',
  {
    pid,
    window_id: opt(windowId),
    steps: Schema.Array(Step).check(Schema.isMaxLength(64)),
    observe: opt(
      Schema.Unknown.annotate({ description: "What to read after the last step: true or read's arguments (default: what changed); false to read nothing." }),
    ),
    delivery_mode: opt(
      Schema.Literals(["background", "foreground"]).annotate({
        description: "Default background. Foreground takes focus and the pointer: only if the user allows it.",
      }),
    ),
    delay_ms: optInt("Pause between steps."),
    op_id: opt(opId),
  },
)
export const Launch = contentTool(
  "launch",
  "Start an app (by name, or the launch_path `apps` gave), optionally opening URLs or files in it. Returns its pid and windows.",
  {
    name: optStr(),
    launch_path: optStr(),
    bundle_id: optStr("macOS."),
    urls: opt(Schema.Array(Schema.String)),
    additional_arguments: opt(Schema.Array(Schema.String)),
    op_id: opt(opId),
  },
)
export const Clipboard = contentTool("clipboard", "Read the clipboard's text, or with `text`, set it.", { text: optStr(), op_id: opt(opId) })
export const DESKTOP_TOOLS = [Health, Apps, Windows, Read, Screen, Zoom, Verify, OpStatus, Act, Launch, Clipboard] as const

const pick = (a: Readonly<Record<string, unknown>>, keys: ReadonlyArray<string>): Record<string, unknown> =>
  Object.fromEntries(keys.flatMap((k) => (a[k] !== undefined && a[k] !== null ? [[k, a[k]] as const] : [])))
class Refused extends Schema.TaggedError<Refused, { readonly brand: unique symbol }>()("Refused", { text: Schema.String }) {}
const answer = <R>(body: Effect.Effect<DesktopContent, Refused | DriverError, R>) =>
  body.pipe(Effect.catch((e) => Effect.succeed(text(e._tag === "Refused" ? e.text : e.reason, true))))

export const desktopTools = Effect.gen(function* () {
  const driver = yield* CuaDriver
  const desktop = yield* Desktop
  const claims = yield* DesktopClaims
  const opRepo = yield* DesktopOpRepo
  const taskRepo = yield* TaskRepo
  const projectRepo = yield* ProjectRepo
  const { hostName: host } = yield* Identity
  const random = yield* SecureRandom.SecureRandom
  yield* (yield* McpServers).serveWhen("desktop", desktop.available)

  const OFF = `Computer use has been turned off on ${host}, so its desktop can't be used. Don't try to work around it: tell the user if the task needs it.`
  const keyOf = Effect.fnUntraced(function* (task: Task) {
    const project = task.project_id === null ? null : Option.getOrNull(yield* projectRepo.get(task.project_id))
    return `${keyPrefix(threadKindOf(task), task, project)}-${task.number}`
  })
  const sessionOf = (caller: LocalCaller) => Effect.map(keyOf(caller.task), (key) => `huntaway-${key}`)
  const driveRaw = Effect.fnUntraced(function* (caller: LocalCaller, tool: string, args: Readonly<Record<string, unknown>>) {
    yield* driver.start
    return yield* driver.call(tool, (yield* driver.has(tool, "session")) ? { ...args, session: yield* sessionOf(caller) } : args)
  })
  const drive = (caller: LocalCaller, tool: string, args: Readonly<Record<string, unknown>>) => Effect.map(driveRaw(caller, tool, args), forAgent)
  const noteTarget = (caller: LocalCaller, a: { readonly pid?: number | undefined; readonly window_id?: number | undefined }) =>
    a.pid === undefined ? Effect.void : claims.setTarget(caller.task.id, a.pid, a.window_id ?? null)
  const checkLock = Effect.flatMap(driver.locked, (locked) =>
    locked === true
      ? Effect.fail(
          new Refused({
            text: `The screen of ${host} is locked, so its desktop can't be used until someone unlocks it. Don't try to unlock it: tell the user.`,
          }),
        )
      : Effect.void,
  )
  const checkClaim = (caller: LocalCaller) =>
    Effect.flatMap(claims.claim(caller.task.id), (h) =>
      h === null
        ? Effect.void
        : Effect.gen(function* () {
            const t = yield* taskRepo.get(h.task_id)
            const who = t === null ? "another task" : `${yield* keyOf(t)} (${quote(t.title, 60)})`
            const ago = Math.round(((yield* Clock.currentTimeMillis) - h.at) / 1000)
            return yield* new Refused({
              text: `${who} is using this desktop (its last action was ${ago}s ago), and only one task drives it at a time. Wait a couple of minutes and try again, or tell the user.`,
            })
          }),
    )
  const reading = <R>(body: Effect.Effect<DesktopContent, Refused | DriverError, R>) =>
    answer(
      Effect.gen(function* () {
        if (!(yield* desktop.enabled)) return text(OFF, true)
        yield* checkLock
        return yield* body
      }),
    )
  const atWindow = (
    caller: LocalCaller,
    a: { readonly pid?: number | undefined; readonly window_id?: number | undefined },
    tool: string,
    args: Readonly<Record<string, unknown>>,
  ) => reading(Effect.andThen(noteTarget(caller, a), drive(caller, tool, args)))
  const noteLaunched = (caller: LocalCaller, { structuredContent: sc }: CuaResult) => {
    const p = isRecord(sc) ? intOrNull(sc["pid"]) : null
    const first: unknown = isRecord(sc) && Array.isArray(sc["windows"]) ? sc["windows"][0] : undefined
    return p === null ? Effect.void : claims.setTarget(caller.task.id, p, isRecord(first) ? intOrNull(first["window_id"]) : null)
  }
  const writing = (
    caller: LocalCaller,
    name: "act" | "launch" | "clipboard",
    a: Readonly<Record<string, unknown>> & { readonly op_id?: string | undefined },
    prepare: Effect.Effect<{ readonly tool: string; readonly args: Readonly<Record<string, unknown>>; readonly summary: string }, Refused | DriverError>,
  ) =>
    answer(
      Effect.gen(function* () {
        if (!(yield* desktop.enabled)) return text(OFF, true)
        const why = readonlyGuard(caller, name, "the desktop")
        if (why !== null) return text(why, true)
        const oid = a.op_id !== undefined && a.op_id !== "" ? a.op_id : null
        const ran = (status: string, result: string | null) =>
          text(
            `op ${oid} already ran (${status}${status === "interrupted" ? ": whether it took effect isn't known; look before acting again" : ""}), so it wasn't run again.${result ? `\n\n${result}` : ""}`,
            status === "failed",
          )
        if (oid !== null) {
          const done = yield* opRepo.find(caller.task.id, oid)
          if (done !== null) return ran(done.status, done.result)
        }
        yield* checkLock
        yield* checkClaim(caller)
        const { tool, args, summary } = yield* prepare
        const op = yield* opRepo.start({
          id: yield* random.uuidV4(),
          task_id: caller.task.id,
          run_id: caller.run.id,
          op_id: oid,
          tool: name,
          summary,
          args: a,
          now: yield* nowTimestamp,
        })
        if (!op.started)
          return op.op.status === "running" ? text(`op ${oid} is already running; call op_status with it later.`, true) : ran(op.op.status, op.op.result)
        const result = yield* driveRaw(caller, tool, args).pipe(
          Effect.tapError((e) => Effect.flatMap(nowTimestamp, (now) => opRepo.finish(op.op.id, "failed", e.reason, now))),
        )
        const told = forAgent(result)
        yield* opRepo.finish(op.op.id, result.isError === true ? "failed" : "ok", resultText(told), yield* nowTimestamp)
        if (name === "launch") yield* noteLaunched(caller, result)
        return told
      }),
    )

  const health = Effect.fnUntraced(function* (caller: LocalCaller) {
    const found = yield* driver.find
    const on = yield* desktop.enabled
    const error = !on
      ? OFF
      : found === null
        ? null
        : yield* driver.start.pipe(
            Effect.as(null),
            Effect.catchTag("DriverError", (e) => Effect.succeed(e.reason)),
          )
    const h = yield* claims.holder
    const holder = h === null ? null : yield* taskRepo.get(h.task_id)
    const status = yield* driver.status
    const out: Record<string, unknown> = {
      host,
      platform: process.platform,
      session: yield* driver.session,
      driver: found === null ? null : { path: found.path, version: status.version ?? found.version, state: status.state, error: error ?? status.error },
      locked: yield* driver.locked,
      in_use_by: holder !== null && holder.id !== caller.task.id ? yield* keyOf(holder) : null,
      you: yield* sessionOf(caller),
    }
    if (yield* driver.has("check_permissions"))
      out["permissions"] = yield* drive(caller, "check_permissions", {}).pipe(
        Effect.map(resultText),
        Effect.catchTag("DriverError", (e) => Effect.succeed(`couldn't check: ${e.reason}`)),
      )
    return text(prettyJson(out))
  })
  const screen = Effect.fnUntraced(function* (a: { readonly pid?: number | undefined; readonly window_id?: number | undefined }, caller: LocalCaller) {
    if (a.pid === undefined) return yield* drive(caller, "get_desktop_state", {})
    yield* noteTarget(caller, a)
    yield* driver.start
    const args: Record<string, unknown> = { ...pick(a, ["pid", "window_id"]), include_screenshot: true }
    if (yield* driver.has("get_window_state", "include_accessibility_tree")) args["include_accessibility_tree"] = false
    return yield* drive(caller, "get_window_state", args)
  })
  const opStatus = Effect.fnUntraced(function* (oid: string, caller: LocalCaller) {
    const op = yield* opRepo.find(caller.task.id, oid)
    if (op === null) return text(`No op ${quote(oid, oid.length)} in this task: it never started, so it didn't run.`)
    const how = op.status === "interrupted" ? " (the board's server stopped while it ran: whether it took effect isn't known, so look before acting again)" : ""
    return text(`op ${op.op_id}: ${op.tool} ${op.summary}: ${op.status}${how}${op.result ? `\n\n${op.result}` : ""}`)
  })

  return [
    localToolHandler(Health, (_, caller) => health(caller)),
    localToolHandler(Apps, (_, caller) => reading(drive(caller, "list_apps", {}))),
    localToolHandler(Windows, (a, caller) => reading(drive(caller, "list_windows", pick(a, ["pid", "app", "on_screen_only"])))),
    localToolHandler(Read, (a, caller) =>
      atWindow(caller, a, "get_window_state", {
        include_screenshot: false,
        ...pick(a, ["pid", "window_id", "query", "since", "max_elements", "max_depth", "include_screenshot"]),
      }),
    ),
    localToolHandler(Screen, (a, caller) => reading(screen(a, caller))),
    localToolHandler(Zoom, (a, caller) => atWindow(caller, a, "zoom", pick(a, ["pid", "window_id", "x1", "y1", "x2", "y2"]))),
    localToolHandler(Verify, (a, caller) => atWindow(caller, a, "verify_state", pick(a, ["pid", "window_id", "expect", "include_screenshot"]))),
    localToolHandler(OpStatus, (a, caller) => opStatus(a.op_id, caller)),
    localToolHandler(Act, (a, caller) =>
      writing(
        caller,
        "act",
        a,
        Effect.gen(function* () {
          if (a.steps.length === 0) return yield* new Refused({ text: "act needs steps: [{tool, args}, …]" })
          yield* noteTarget(caller, a)
          const args: Record<string, unknown> = { observe: {}, ...pick(a, ["pid", "window_id", "steps", "observe", "delivery_mode", "delay_ms"]) }
          if (args["observe"] === false) delete args["observe"]
          return { tool: "run_steps", args, summary: actSummary(a.steps) }
        }),
      ),
    ),
    localToolHandler(Launch, (a, caller) =>
      writing(
        caller,
        "launch",
        a,
        Effect.succeed({
          tool: "launch_app",
          args: pick(a, ["name", "launch_path", "bundle_id", "urls", "additional_arguments"]),
          summary: `launch ${a.name ?? a.launch_path ?? a.bundle_id ?? "an app"}`,
        }),
      ),
    ),
    localToolHandler(Clipboard, (a, caller) =>
      writing(
        caller,
        "clipboard",
        a,
        Effect.gen(function* () {
          if (a.text !== undefined) return { tool: "clipboard_write", args: { text: a.text }, summary: `copy ${quote(a.text, 40)}` }
          yield* driver.start
          return {
            tool: "clipboard_read",
            args: (yield* driver.has("clipboard_read", "include_text")) ? { include_text: true } : {},
            summary: "read the clipboard",
          }
        }),
      ),
    ),
  ]
})

export const DesktopTools = McpServers.register("desktop", desktopTools)
