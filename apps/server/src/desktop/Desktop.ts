import { Clock, Context, Effect, Layer, Ref } from "effect"
import { Digest } from "effect/crypto"
import { Conflict, NotFound, Unavailable } from "@huntaway/contracts"
import type { DesktopCheck, DesktopFrame, DesktopFrameResult, DesktopStatus, TaskDesktop, TaskId } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { SettingsRepo } from "../settings/SettingsRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { CuaDriver } from "./CuaDriver.ts"
import { CuaInstall } from "./CuaInstall.ts"
import { imageOf, pinnedRelease, structuredNumber, textsOf } from "./cua.ts"
import { DesktopClaims } from "./DesktopClaims.ts"
import { DesktopOpRepo } from "./DesktopOpRepo.ts"

export const SETTING = "desktop_tools"
const FRAME_MS = 400

export class Desktop extends Context.Service<Desktop>()("huntaway-server/desktop/Desktop", {
  make: Effect.gen(function* () {
    const settings = yield* SettingsRepo
    const driver = yield* CuaDriver
    const installs = yield* CuaInstall
    const claims = yield* DesktopClaims
    const opRepo = yield* DesktopOpRepo
    const taskRepo = yield* TaskRepo
    const digest = yield* Digest.Digest
    const encoder = new TextEncoder()
    const frames = yield* Ref.make<ReadonlyMap<string, { readonly at: number; readonly frame: DesktopFrame }>>(new Map())
    const release = (yield* ServerConfig).cuaRelease ?? pinnedRelease(process.platform, process.arch)
    const enabled = Effect.map(settings.get(SETTING), (v) => v === "true")

    const status = Effect.gen(function* () {
      const holder = yield* claims.holder
      const task = holder === null ? null : yield* taskRepo.get(holder.task_id)
      return {
        enabled: yield* enabled,
        platform: process.platform,
        release: release === null ? null : { version: release.version, bytes: release.bytes },
        installed: yield* driver.find,
        install: yield* installs.current,
        driver: { ...(yield* driver.status), stderr: (yield* driver.stderr).split("\n").slice(-20).join("\n") },
        session: yield* driver.session,
        locked: yield* driver.locked,
        in_use_by: task === null ? null : { task_id: task.id, title: task.title },
      } satisfies DesktopStatus
    })

    return {
      enabled,
      available: Effect.flatMap(enabled, (on) => (on ? Effect.map(driver.find, (found) => found !== null) : Effect.succeed(false))),
      release,
      status,
      setEnabled: Effect.fn("Desktop.setEnabled")(function* (on: boolean) {
        yield* settings.set(SETTING, on ? "true" : null)
        if (!on) yield* driver.stop
        return yield* status
      }),
      install: Effect.gen(function* () {
        if (release === null)
          return yield* new Unavailable({ what: "Cua Driver", reason: `Cua Driver has no release for ${process.platform} on ${process.arch}` })
        yield* installs.start(release)
        return yield* status
      }),
      uninstall: Effect.gen(function* () {
        const j = yield* installs.current
        if (j !== null && j.phase !== "done" && j.phase !== "failed") return yield* new Conflict({ reason: "in_use", detail: "Cua Driver is being installed" })
        yield* driver.stop
        yield* installs.uninstall
        return yield* status
      }),
      stop: Effect.andThen(driver.stop, status),
      check: Effect.gen(function* () {
        const said = yield* Effect.gen(function* () {
          yield* driver.start
          return (yield* driver.has("check_permissions"))
            ? textsOf((yield* driver.call("check_permissions", {}, "30 seconds")).content ?? [])
            : "The driver started."
        }).pipe(Effect.catchTag("DriverError", (e) => Effect.succeed(e.reason)))
        return { ...(yield* status), check: said } satisfies DesktopCheck
      }),
      frame: Effect.fn("Desktop.frame")(function* (q: {
        readonly task_id?: TaskId | undefined
        readonly pid?: number | undefined
        readonly window_id?: number | undefined
        readonly if_none_match?: string | undefined
      }): Effect.fn.Return<DesktopFrameResult> {
        if (!(yield* enabled)) return { frame: null, reason: "Computer use is off on this host." }
        if ((yield* driver.status).state !== "running") return { frame: null, reason: "The driver isn't running: it starts when an agent uses the desktop." }
        if ((yield* driver.locked) === true) return { frame: null, reason: "The screen is locked." }
        const target = q.task_id === undefined ? null : yield* claims.target(q.task_id)
        const pid = q.pid ?? target?.pid ?? null
        const windowId = q.window_id ?? target?.window_id ?? null
        const key = `${pid}:${windowId}`
        const now = yield* Clock.currentTimeMillis
        const reply = (f: DesktopFrame): DesktopFrameResult =>
          q.if_none_match !== undefined && q.if_none_match === f.hash ? { frame: null, unchanged: true } : { frame: f }
        const kept = (yield* Ref.get(frames)).get(key)
        if (kept !== undefined && now - kept.at < FRAME_MS) return reply(kept.frame)
        const looked = yield* Effect.result(
          Effect.gen(function* () {
            if (pid === null) return yield* driver.call("get_desktop_state", {}, "15 seconds")
            const args: Record<string, unknown> = { pid, include_screenshot: true, ...(windowId === null ? {} : { window_id: windowId }) }
            if (yield* driver.has("get_window_state", "include_accessibility_tree")) args["include_accessibility_tree"] = false
            if (yield* driver.has("get_window_state", "display_only")) args["display_only"] = true
            if (yield* driver.has("get_window_state", "max_image_dimension")) args["max_image_dimension"] = 1280
            return yield* driver.call("get_window_state", args, "15 seconds")
          }),
        )
        if (looked._tag === "Failure") return { frame: null, reason: looked.failure.reason }
        const img = imageOf(looked.success)
        if (img === null) {
          const why = textsOf(looked.success.content ?? [])
          return { frame: null, reason: looked.success.isError === true && why !== "" ? why.slice(0, 300) : "The driver returned no image." }
        }
        const f: DesktopFrame = {
          mime: img.mime,
          data: img.data,
          width: structuredNumber(looked.success, "screenshot_width"),
          height: structuredNumber(looked.success, "screenshot_height"),
          pid,
          window_id: windowId,
          at: yield* nowTimestamp,
          hash: yield* digest.digestHex(Digest.sha256, encoder.encode(img.data)),
        }
        yield* Ref.update(frames, (all) => new Map([...[...all].filter(([, held]) => now - held.at < FRAME_MS), [key, { at: now, frame: f }]]))
        return reply(f)
      }),
      ops: Effect.fn("Desktop.ops")(function* (id: TaskId) {
        const task = yield* taskRepo.get(id)
        if (task === null) return yield* new NotFound({ what: "task", id })
        return { ops: yield* opRepo.ofTask(task.id), target: yield* claims.target(task.id) } satisfies TaskDesktop
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
