import { Effect, Option, Schema } from "effect"
import type { Tool } from "effect/ai"
import type { Invalid, NotFound, Space, Unavailable } from "@huntaway/contracts"
import { CuaResult, forAgent, text } from "../desktop/cua.ts"
import type { DesktopContent } from "../desktop/cua.ts"
import { McpHooks } from "../mcp/McpHooks.ts"
import { localToolHandler, McpServers } from "../mcp/McpServers.ts"
import type { LocalCaller } from "../mcp/tool.ts"
import { contentTool, lookTool, opt, optBool, optInt, optStr, prettyJson, readonlyGuard, str } from "../mcp/toolHelpers.ts"
import { Identity } from "../platform/Identity.ts"
import { Listening } from "../platform/Listening.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { driverTools, HIDDEN_TOOLS, readOnly, toolDetail, toolsSummary } from "./spacesd.ts"
import { SignIns } from "./SignIns.ts"
import { maskUsername, originOf } from "./signInFill.ts"
import { BASH_MAX_SECONDS, Spaces } from "./Spaces.ts"
import { Teleport } from "./Teleport.ts"
import { approvedSites, askInput, checkSites, pickProfile, REQUEST_TOOL } from "./teleport/request.ts"
import type { Candidate } from "./teleport/request.ts"

const space = str("The Space's id, or its name (from `list_spaces`).")

export const ListSpaces = lookTool(
  "list_spaces",
  "This host's Spaces (Linux desktops in Docker): id, name, state (preparing, running, stopped, failed) and detail.",
  {},
)
export const CreateSpace = contentTool(
  "create_space",
  "Make a Space, a Linux desktop (Ubuntu, XFCE, Firefox, Chromium) in Docker on this host, and wait until it's running. The first one on a host downloads and builds its image, which takes minutes; later ones start in seconds. With `reuse` (the default), a Space of that name already here is used instead, started if it's stopped.",
  { name: str("What the board shows it as, up to 60 characters."), reuse: optBool("Use a Space of that name if there is one (default true).") },
)
export const StartSpace = contentTool("start_space", "Start a stopped Space and wait until it's running.", { space })
export const StopSpace = contentTool("stop_space", "Stop a Space. Its files stay; `start_space` brings it back.", { space })
export const DeleteSpace = contentTool("delete_space", "Delete a Space and everything in it. Asks the user first.", { space })
export const SpaceBash = contentTool(
  "space_bash",
  `Run a shell command (bash -l) in a running Space, as its desktop user \`cua\` in their home folder, with the desktop on DISPLAY. Returns the exit code and output (the end of it, when it's long). GUI apps started here should be left running with \`nohup … &\`.`,
  { space, command: Schema.String, timeout: optInt(`Seconds before it's stopped (default 120, at most ${BASH_MAX_SECONDS}).`) },
)
export const SpaceListTools = lookTool(
  "space_list_tools",
  "The tools of a running Space's Cua Driver, one line each (name, whether it only looks, its arguments, what it does); with `tool`, that tool's full description and argument schema. Call them with `space_call_tool`.",
  { space, tool: optStr("One tool to describe in full.") },
)
export const SpaceCallTool = contentTool(
  "space_call_tool",
  'Call one of a running Space\'s Cua Driver tools (see `space_list_tools`) with its arguments, e.g. {"tool": "get_desktop_state"} for a screenshot, {"tool": "list_windows"}, {"tool": "get_window_state", "args": {"pid": 226, "window_id": 12582931, "query": "Save"}}, {"tool": "run_steps", "args": {"pid": 226, "window_id": 12582931, "steps": [{"tool": "click", "args": {"x": 120, "y": 40}}]}}. Returns what the driver does: text, images and its structured fields.',
  { space, tool: Schema.String, args: opt(Schema.Record(Schema.String, Schema.Unknown).annotate({ description: "The tool's arguments." })) },
)
export const SpaceView = lookTool(
  "space_view",
  "A link for the user to watch and use a running Space's desktop in their browser, good for an hour. Give it to the user; don't open it yourself.",
  { space },
)
export const SpaceSignIn = contentTool(
  "space_sign_in",
  "Sign in to a website in a running Space's browser with a username and password the user saved on the board (HE-48), after the user approves it. You never see the password: the board types it into the page itself, only on the saved site's exact origin, and submits the form. Without `target_id` and `tab_id`, it opens `url` in a fresh Chromium of its own and returns that tab (its `session`, `target_id` and `tab_id`) for you to carry on in; with them (and `session`, from your own `get_browser_state`), it fills that tab, which must already show the sign-in page. Returns the tab it filled and where it went. Never ask the user for a password; if none is saved for the site, ask them to add one in Settings → Profiles → Site sign-ins. Two-factor codes are the user's to enter, in the Space's viewer.",
  {
    space,
    url: str("The site's sign-in page (http or https): its origin picks the saved sign-in."),
    sign_in: optStr("Which saved sign-in, by id, when the site has several (the answer lists them)."),
    session: optStr("Your Cua Driver session label for the tab, if you used one."),
    target_id: optStr("Your tab's browser target, from get_browser_state."),
    tab_id: optStr("Your tab, from get_browser_state."),
  },
)
export const SpaceRequestSignIns = contentTool(
  "space_request_sign_ins",
  'Ask the user to bring their own sign-ins for some sites from the host\'s browser into a running Space, so its browser starts out signed in (teleport: cookies and local storage, not saved passwords). Give the sites as registrable domains ("github.com", "figma.com"). It asks the user itself, whatever the mode: the card names the Space, the browser profile and the sites, and the user can untick any of them before allowing it. Only sites the host\'s browser holds are offered, and identity providers (google.com, microsoftonline.com, apple.com, okta.com…) are left unticked unless the user ticks them. Returns which sites were brought; a denial sends nothing.',
  { space, sites: Schema.Array(str("A registrable domain to bring sign-ins for.")).annotate({ description: "The sites to bring sign-ins for." }) },
)
export const SPACES_TOOLS = [
  ListSpaces,
  CreateSpace,
  StartSpace,
  StopSpace,
  DeleteSpace,
  SpaceBash,
  SpaceListTools,
  SpaceCallTool,
  SpaceView,
  SpaceSignIn,
  SpaceRequestSignIns,
] as const

export const OUTPUT_MAX = 30_000
const decodeResult = Schema.decodeUnknownOption(CuaResult)
const shown = ({ id, name, state, detail, created_at }: Space) => ({ id, name, state, detail, created_at })
export const tail = (s: string, max = OUTPUT_MAX): string => (s.length <= max ? s : `[… ${s.length - max} characters left out …]\n${s.slice(-max)}`)
const told = (s: Space, verb: string) =>
  s.state === "running"
    ? text(`${verb} ${s.name} (${s.id}).\n\n${prettyJson(shown(s))}`)
    : text(`${s.name} (${s.id}) is ${s.state}${s.detail === null ? "" : `: ${s.detail}`}.\n\n${prettyJson(shown(s))}`, s.state === "failed")

export const spacesTools = Effect.gen(function* () {
  const spaces = yield* Spaces
  const signIns = yield* SignIns
  const teleport = yield* Teleport
  const hooks = yield* McpHooks
  const settings = yield* HostSettings
  const listening = yield* Listening
  const { hostName } = yield* Identity
  yield* (yield* McpServers).serveWhen("spaces", spaces.toolsAvailable)

  const OFF = `Spaces have been turned off for agents on ${hostName}. Don't try to work around it: tell the user if the task needs them.`
  const answer = <R>(body: Effect.Effect<DesktopContent, NotFound | Unavailable | Invalid, R>) =>
    Effect.flatMap(spaces.toolsEnabled, (on) => (on ? body : Effect.succeed(text(OFF, true)))).pipe(
      Effect.catch((e) =>
        Effect.succeed(
          e._tag === "NotFound"
            ? text(e.what === "space" ? `There's no Space ${e.id} on ${hostName}: list_spaces shows them.` : `No ${e.what} ${e.id}.`, true)
            : text(e.reason, true),
        ),
      ),
    )
  const acting = <R>(caller: LocalCaller, tool: string, body: Effect.Effect<DesktopContent, NotFound | Unavailable | Invalid, R>) => {
    const why = readonlyGuard(caller, tool, "Spaces")
    return answer(why === null ? body : Effect.succeed(text(why, true)))
  }
  const toolsOf = (id: string, caller: LocalCaller) =>
    Effect.map(spaces.driver(id, caller.task.id, "tools/list", {}), (a) => ("error" in a ? { error: a.error } : { tools: driverTools(a.result) }))

  const create = Effect.fnUntraced(function* (name: string, reuse: boolean) {
    if (reuse) {
      const found = yield* spaces.find(name).pipe(
        Effect.asSome,
        Effect.catchTag("NotFound", () => Effect.succeedNone),
      )
      if (Option.isSome(found)) {
        const s = found.value
        const kept =
          s.state === "stopped" || s.state === "failed"
            ? yield* spaces.start(s.id).pipe(
                Effect.as(true),
                Effect.catchTag("NotFound", () => Effect.as(spaces.remove(s.id), false)),
              )
            : true
        if (kept) return told(yield* spaces.settled(s.id), "Using the Space")
      }
    }
    return told(yield* spaces.settled((yield* spaces.create({ name })).id), "Made the Space")
  })
  const remove = Effect.fnUntraced(function* (caller: LocalCaller, ref: string) {
    const s = yield* spaces.find(ref)
    const asked = yield* Effect.result(hooks.askRule(caller, `mcp__spaces__${DeleteSpace.name}`, { space: s.id, name: s.name }, null))
    if (asked._tag === "Failure") return text(`${s.name} wasn't deleted: ${asked.failure.message}`, true)
    yield* spaces.remove(s.id)
    return text(`Deleted the Space ${s.name} (${s.id}).`)
  })
  const bash = Effect.fnUntraced(function* (ref: string, command: string, timeout: number | undefined) {
    const r = yield* spaces.bash((yield* spaces.find(ref)).id, command, timeout ?? 120)
    const out = [
      `exit code ${r.code}${r.code === 124 ? " (timed out)" : ""}`,
      ...(r.stdout ? [`stdout:\n${tail(r.stdout)}`] : []),
      ...(r.stderr ? [`stderr:\n${tail(r.stderr)}`] : []),
    ]
    return text(out.join("\n\n"), r.code !== 0)
  })
  const listTools = Effect.fnUntraced(function* (caller: LocalCaller, ref: string, tool: string | undefined) {
    const s = yield* spaces.find(ref)
    const listed = yield* toolsOf(s.id, caller)
    if ("error" in listed) return text(listed.error, true)
    if (tool === undefined) return text(`Cua Driver's tools in ${s.name}:\n${toolsSummary(listed.tools)}`)
    const one = listed.tools.find((t) => t.name === tool)
    return one ? text(toolDetail(one)) : text(`${s.name}'s Cua Driver has no tool ${tool}: space_list_tools lists them.`, true)
  })
  const callTool = Effect.fnUntraced(function* (caller: LocalCaller, ref: string, tool: string, args: Readonly<Record<string, unknown>>) {
    const s = yield* spaces.find(ref)
    if (HIDDEN_TOOLS.has(tool)) return text(`${tool} isn't one of the desktop's tools: use the spaces server's own.`, true)
    const why = readonlyGuard(caller, tool, "Spaces")
    if (why !== null) {
      const listed = yield* toolsOf(s.id, caller)
      if ("error" in listed) return text(listed.error, true)
      const found = listed.tools.find((t) => t.name === tool)
      if (found === undefined || !readOnly(found)) return text(why, true)
    }
    const ans = yield* spaces.driver(s.id, caller.task.id, "tools/call", { name: tool, arguments: args })
    return "error" in ans
      ? text(ans.error, true)
      : Option.match(decodeResult(ans.result), { onNone: () => text("Cua Driver's answer didn't parse.", true), onSome: forAgent })
  })
  const view = Effect.fnUntraced(function* (caller: LocalCaller, ref: string) {
    const s = yield* spaces.find(ref)
    const v = yield* spaces.view(s.id, readonlyGuard(caller, "space_view", "Spaces") === null)
    const set = (yield* settings.get).public_url?.trim() ?? ""
    const board = (set || `http://127.0.0.1:${yield* listening.port}`).replace(/\/+$/u, "")
    return text(`${board}${v.relay_path}${v.fragment}\n\nThe link opens ${s.name}'s desktop until ${v.expires_at}.`)
  })
  const signIn = Effect.fnUntraced(function* (caller: LocalCaller, a: Tool.Parameters<typeof SpaceSignIn>) {
    const s = yield* spaces.find(a.space)
    const origin = originOf(a.url)
    if (origin === null) return text(`${a.url} isn't a website's address: give the sign-in page's http:// or https:// URL.`, true)
    const saved = yield* signIns.forSite(caller.task.profile_id, a.url)
    const named = a.sign_in === undefined ? saved : saved.filter((x) => x.id === a.sign_in)
    const listed = saved.map((x) => `- ${x.id}: ${maskUsername(x.username)}${x.label === null ? "" : ` (${x.label})`}`).join("\n")
    if (saved.length === 0)
      return text(
        `The user has no sign-in saved for ${origin}. Ask them to add one (Settings → Profiles → Site sign-ins), then call space_sign_in again; never ask them for the password itself.`,
        true,
      )
    if (named.length === 0) return text(`There's no sign-in ${a.sign_in ?? ""} for ${origin}. The saved ones:\n${listed}`, true)
    const one = named[0]
    if (one === undefined || named.length > 1) return text(`The user has several sign-ins for ${origin}: name one with sign_in.\n${listed}`, true)
    const asked = yield* Effect.result(
      hooks.askRule(
        caller,
        `mcp__spaces__${SpaceSignIn.name}`,
        { space: s.name, site: origin, username: maskUsername(one.username), sign_in: one.label ?? one.id },
        null,
      ),
    )
    if (asked._tag === "Failure") return text(`Not signed in to ${origin}: ${asked.failure.message}`, true)
    const done = yield* signIns.signIn(s.id, caller.task.id, one.id, { url: a.url, tab: { session: a.session, target_id: a.target_id, tab_id: a.tab_id } })
    const next = done.submitted
      ? "Check the page shows the signed-in state (get_browser_state with this session, target_id and tab_id); a code the site asks for next is the user's to enter in the Space's viewer (space_view)."
      : "No submit button was found: the fields are filled, so submit the form yourself (press Enter in the password field)."
    const leaked = done.password_in_address
      ? "\n\nThe site sent the form by GET, which put the password in the tab's address: the tab was taken to the same page without it. Tell the user: the site may keep it in its logs."
      : ""
    return text(`Signed in to ${origin} as ${done.username_hint} in ${s.name}.\n\n${prettyJson(done)}\n\n${next}${leaked}`)
  })
  const requestSignIns = Effect.fnUntraced(function* (caller: LocalCaller, ref: string, sites: ReadonlyArray<string>) {
    const s = yield* spaces.find(ref)
    if (s.state !== "running") return text(`${s.name} isn't running: start it with start_space first.`, true)
    const { valid, invalid } = checkSites(sites)
    if (valid.length === 0)
      return text(`Give sites as registrable domains, like github.com or bbc.co.uk${invalid.length > 0 ? ` (not: ${invalid.join(", ")})` : ""}.`, true)
    const candidates: Array<Candidate> = []
    for (const src of yield* teleport.sources) {
      for (const p of src.profiles) {
        const listed = yield* Effect.option(teleport.sites(src.key, p.id))
        if (Option.isSome(listed))
          candidates.push({ browser: src.key, browserLabel: src.label, profile: p.id, profileLabel: p.label, sites: listed.value.sites })
      }
    }
    const picked = pickProfile(candidates, valid)
    if (picked === null) return text(`No browser profile on ${hostName} holds sign-ins for ${valid.join(", ")}.`, true)
    const input = askInput(s, picked, valid)
    const asked = yield* Effect.result(hooks.askRule(caller, REQUEST_TOOL, input, null))
    if (asked._tag === "Failure") return text(`No sign-ins were brought into ${s.name}: ${asked.failure.message}`, true)
    const chosen = approvedSites(
      asked.success,
      input.offered.map((o) => o.site),
    )
    if (chosen.length === 0) return text(`The user left no sites ticked, so nothing was brought into ${s.name}.`, true)
    const r = yield* teleport.bring({ id: s.id, browser: picked.browser, profile: picked.profile, sites: chosen })
    const left = valid.filter((v) => !chosen.includes(v))
    return text(
      [
        `Brought sign-ins for ${chosen.join(", ")} into ${s.name} from ${picked.browserLabel} (${picked.profileLabel}).`,
        ...(left.length > 0 ? [`Not brought: ${left.join(", ")}.`] : []),
        ...(invalid.length > 0 ? [`Not sites (a subdomain, or a public suffix such as com), so not offered: ${invalid.join(", ")}.`] : []),
        ...(r.skipped.length > 0 ? [`Skipped: ${r.skipped.join("; ")}.`] : []),
        "The Space's browser starts out signed in to those sites the next time it opens.",
      ].join("\n"),
    )
  })

  return [
    localToolHandler(ListSpaces, () => answer(Effect.map(spaces.status, (st) => text(prettyJson(st.spaces.map(shown)))))),
    localToolHandler(CreateSpace, (a, caller) => acting(caller, CreateSpace.name, create(a.name, a.reuse ?? true))),
    localToolHandler(StartSpace, (a, caller) =>
      acting(
        caller,
        StartSpace.name,
        Effect.flatMap(spaces.find(a.space), (s) =>
          Effect.andThen(
            spaces.start(s.id),
            Effect.map(spaces.settled(s.id), (r) => told(r, "Started the Space")),
          ),
        ),
      ),
    ),
    localToolHandler(StopSpace, (a, caller) =>
      acting(
        caller,
        StopSpace.name,
        Effect.flatMap(spaces.find(a.space), (s) => Effect.map(spaces.stop(s.id), (r) => told(r, "Stopped the Space"))),
      ),
    ),
    localToolHandler(DeleteSpace, (a, caller) => acting(caller, DeleteSpace.name, remove(caller, a.space))),
    localToolHandler(SpaceBash, (a, caller) => acting(caller, SpaceBash.name, bash(a.space, a.command, a.timeout))),
    localToolHandler(SpaceListTools, (a, caller) => answer(listTools(caller, a.space, a.tool))),
    localToolHandler(SpaceCallTool, (a, caller) => answer(callTool(caller, a.space, a.tool, a.args ?? {}))),
    localToolHandler(SpaceView, (a, caller) => answer(view(caller, a.space))),
    localToolHandler(SpaceSignIn, (a, caller) => acting(caller, SpaceSignIn.name, signIn(caller, a))),
    localToolHandler(SpaceRequestSignIns, (a, caller) => acting(caller, SpaceRequestSignIns.name, requestSignIns(caller, a.space, a.sites))),
  ]
})

export const SpacesTools = McpServers.register("spaces", spacesTools)
