import { Effect, Layer } from "effect"
import { AdminRpcs, AnalyticsRpcs, BoardRpcs, HostRpcGroup, Invalid, PluginRpcs, Session, SpeechRpcs, TelemetryRpcs } from "@huntaway/contracts"
import { Analytics } from "../analytics/Analytics.ts"
import { Disk } from "../analytics/Disk.ts"
import { Board } from "../board/Board.ts"
import { PullRequests } from "../github/PullRequests.ts"
import { Lag } from "../platform/Lag.ts"
import { Telemetry } from "../platform/Telemetry.ts"
import { Plugins } from "../plugins/Plugins.ts"
import { Usage } from "../profiles/Usage.ts"
import { PROJECT_PROMPT_DEFAULTS } from "../prompts/projectDefaults.ts"
import { About } from "../settings/About.ts"
import { Folders } from "../settings/Folders.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { Speech } from "../speech/Speech.ts"
import { Releases } from "../update/Releases.ts"
import { Service } from "../update/Service.ts"
import { Updater } from "../update/Updater.ts"

export const HostHandlers = HostRpcGroup.toLayer(
  Effect.gen(function* () {
    const about = yield* About
    const settings = yield* HostSettings
    const folders = yield* Folders
    const usage = yield* Usage
    return HostRpcGroup.of({
      "host.info": () => about.info,
      "host.settings": () => settings.get,
      "host.updateSettings": ({ patch }) => settings.update(patch),
      "host.listDirs": ({ path }) => folders.list(path),
      "host.usage": ({ refresh }) => usage.list(refresh ?? false),
      "host.defaultPrompts": () => Effect.succeed(PROJECT_PROMPT_DEFAULTS),
    })
  }),
)

const HostExtras = AdminRpcs.merge(TelemetryRpcs, AnalyticsRpcs, BoardRpcs, PluginRpcs, SpeechRpcs)
export const AllHostHandlers = Layer.merge(
  HostHandlers,
  HostExtras.toLayer(
    Effect.gen(function* () {
      const updater = yield* Updater
      const releases = yield* Releases
      const service = yield* Service
      const telemetry = yield* Telemetry
      const lag = yield* Lag
      const analytics = yield* Analytics
      const disk = yield* Disk
      const board = yield* Board
      const pullRequests = yield* PullRequests
      const plugins = yield* Plugins
      const speech = yield* Speech
      return HostExtras.of({
        "admin.status": () => updater.status,
        "admin.restart": ({ rebuild }) => updater.restart(rebuild ?? false),
        "admin.update": (request) => updater.update(request),
        "admin.checkRelease": () => Effect.andThen(releases.check, updater.status),
        "admin.updateRelease": ({ version }) => releases.update(version),
        "admin.rollback": () => releases.rollback,
        "admin.installService": () => service.installAndSwitch,
        "admin.telemetry": () => telemetry.status,
        "admin.updateTelemetry": ({ patch }) => telemetry.update(patch),
        "admin.testTelemetry": ({ patch }) => telemetry.test(patch),
        "admin.eventLoop": ({ reset }) => Effect.tap(lag.report, () => (reset === true ? lag.reset : Effect.void)),
        "analytics.report": ({ profile_id, from, to }) => analytics.report(profile_id, from, to),
        "analytics.contextStats": ({ profile_id, from, to }) => analytics.contextStats(profile_id, from, to),
        "analytics.tokenStats": ({ profile_id, from, to }) => analytics.tokenStats(profile_id, from, to),
        "analytics.diskUsage": ({ profile_id }) => disk.report(profile_id),
        "board.watch": ({ since, events_only, compact, deltas }) => board.watch(events_only === true ? "events" : since, { compact, deltas }),
        "board.previewStatus": ({ url }) =>
          url.startsWith("http://") || url.startsWith("https://")
            ? pullRequests.previewStatus(url)
            : Effect.fail(new Invalid({ field: "url", reason: "url must be http(s)" })),
        "plugins.list": () => plugins.list,
        "plugins.page": (request) => Effect.flatMap(Session, (s) => plugins.page(request, s)),
        "plugins.call": ({ plugin, method, payload }) => Effect.flatMap(Session, (s) => plugins.call(plugin, method, payload, s)),
        "speech.status": () => speech.status,
        "speech.download": ({ model }) => speech.download(model),
        "speech.cancel": () => speech.cancel,
        "speech.remove": ({ model }) => speech.remove(model),
        "speech.select": ({ model }) => speech.select(model),
        "speech.transcribe": ({ audio }) => speech.transcribe(audio),
      })
    }),
  ),
)
