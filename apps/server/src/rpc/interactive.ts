import { Effect } from "effect"
import { BrowserRpcs, DesktopRpcs, SpacesRpcs, TeleportRpcs, TerminalRpcs, Unavailable } from "@huntaway/contracts"
import { Browsers } from "../browser/Browsers.ts"
import { Desktop } from "../desktop/Desktop.ts"
import { SignIns } from "../spaces/SignIns.ts"
import { Spaces } from "../spaces/Spaces.ts"
import { Teleport } from "../spaces/Teleport.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Terminals } from "../terminal/Terminals.ts"
import { notFound, taskNotFound } from "./errors.ts"

const toolNotFound = notFound("terminal tool")
const termUnavailable = (e: { readonly reason: string }) => Effect.fail(new Unavailable({ what: "terminal", reason: e.reason }))
const InteractiveRpcs = BrowserRpcs.merge(DesktopRpcs, SpacesRpcs, TeleportRpcs, TerminalRpcs)

export const AllInteractiveHandlers = InteractiveRpcs.toLayer(
  Effect.gen(function* () {
    const browsers = yield* Browsers
    const tasks = yield* Tasks
    const desktop = yield* Desktop
    const spaces = yield* Spaces
    const signIns = yield* SignIns
    const teleport = yield* Teleport
    const terminals = yield* Terminals
    return InteractiveRpcs.of({
      "browser.open": ({ task_id, width, height, url }) =>
        browsers.ticket(task_id, "view", { width, height, url }).pipe(
          Effect.map((ticket) => ({ ticket })),
          Effect.catchTag("TaskNotFound", taskNotFound),
        ),
      "browser.pane": ({ task_id }) =>
        browsers.ticket(task_id, "desktop").pipe(
          Effect.map((ticket) => ({ ticket })),
          Effect.catchTag("TaskNotFound", taskNotFound),
        ),
      "browser.status": ({ task_id }) =>
        tasks.get(task_id).pipe(
          Effect.andThen(browsers.state(task_id)),
          Effect.map((s) => (s === null ? null : { url: s.url, title: s.title, loading: s.loading })),
          Effect.catchTag("TaskNotFound", taskNotFound),
        ),
      "desktop.status": () => desktop.status,
      "desktop.setEnabled": ({ enabled }) => desktop.setEnabled(enabled),
      "desktop.install": () => desktop.install,
      "desktop.uninstall": () => desktop.uninstall,
      "desktop.stop": () => desktop.stop,
      "desktop.check": () => desktop.check,
      "desktop.frame": (q) => desktop.frame(q),
      "desktop.ops": ({ task_id }) => desktop.ops(task_id),
      "spaces.status": () => spaces.status,
      "spaces.create": (input) => spaces.create(input),
      "spaces.start": ({ id }) => spaces.start(id),
      "spaces.stop": ({ id }) => spaces.stop(id),
      "spaces.delete": ({ id }) => spaces.remove(id),
      "spaces.syncAgents": ({ id }) => spaces.syncAgents(id),
      "spaces.setAgentTools": ({ enabled }) => spaces.setAgentTools(enabled),
      "spaces.view": ({ id, interactive }) => spaces.view(id, interactive ?? true),
      "signIns.list": ({ profile_id }) => signIns.list(profile_id),
      "signIns.create": (input) => signIns.create(input),
      "signIns.update": (input) => signIns.update(input),
      "signIns.delete": ({ id }) => signIns.remove(id),
      "spaces.signIn": ({ id, sign_in_id }) => signIns.signIn(id, "board", sign_in_id, {}),
      "teleport.sources": () => teleport.sources,
      "teleport.sites": ({ browser, profile }) => teleport.sites(browser, profile),
      "teleport.bring": (input) => teleport.bring(input),
      "teleport.imports": ({ id }) => teleport.imports(id),
      "teleport.remove": ({ import_id }) => teleport.remove(import_id),
      "terminal.status": ({ task_id, tool }) =>
        terminals.status(task_id, tool ?? null).pipe(Effect.catchTags({ TaskNotFound: taskNotFound, ToolNotFound: toolNotFound })),
      "terminal.open": ({ task_id, tool }) =>
        terminals.open(task_id, tool ?? null).pipe(
          Effect.map((ticket) => ({ ticket })),
          Effect.catchTags({ TaskNotFound: taskNotFound, ToolNotFound: toolNotFound, TerminalUnavailable: termUnavailable }),
        ),
      "terminal.kill": ({ task_id, tool }) => terminals.kill(task_id, tool ?? null).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
      "terminal.keepalive": ({ task_id, tool }) => terminals.keepalive(task_id, tool).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
    })
  }),
)
