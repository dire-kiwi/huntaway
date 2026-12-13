import { Config, Context, Effect, FileSystem, Layer } from "effect"
import { Capability, PROTOCOL } from "@huntaway/contracts"
import type { Health, HostInfo } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Identity } from "../platform/Identity.ts"
import { onPath } from "../platform/onPath.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { SettingsRepo } from "./SettingsRepo.ts"

export class About extends Context.Service<About>()("huntaway-server/settings/About", {
  make: Effect.gen(function* () {
    const identity = yield* Identity
    const config = yield* ServerConfig
    const dataDir = yield* DataDir
    const settings = yield* SettingsRepo
    const proc = yield* Proc
    const fs = yield* FileSystem.FileSystem
    const capabilities: ReadonlyArray<string> = [
      Capability.settingsSync,
      Capability.mesh,
      Capability.devicePairing,
      Capability.images,
      Capability.projectAssistants,
    ]
    const head =
      config.sourceDir === null
        ? null
        : yield* proc.run("git", ["rev-parse", "HEAD"], { cwd: config.sourceDir }).pipe(
            Effect.map((r) => (r.code === 0 && r.stdout.trim() !== "" ? r.stdout.trim() : null)),
            Effect.orElseSucceed(() => null),
          )
    const commit = head ?? config.commit
    const updatesFrom = config.sourceDir !== null ? "checkout" : config.releaseRepo !== null ? "releases" : null
    const health: Health = { ok: true, host_id: identity.hostId, name: identity.hostName, version: config.version, protocol: PROTOCOL, capabilities, commit }
    const path = yield* Config.String("PATH").pipe(Config.withDefault(""))
    const codex = yield* onPath(fs, path, config.codexBin)
    const acp = yield* onPath(fs, path, "agy")
    const clis = ["claude", ...(codex ? ["codex"] : []), ...(acp ? ["acp"] : [])]
    const info = Effect.map(settings.get("host_role"), (v): HostInfo => ({
      host_id: identity.hostId,
      host_name: identity.hostName,
      build_id: config.commit ?? config.version,
      version: config.version,
      protocol: PROTOCOL,
      capabilities,
      read_only: false,
      commit,
      updates_from: updatesFrom,
      agents: !config.noAgents,
      agent_clis: config.noAgents ? [] : clis,
      data_dir: dataDir.root,
      hostname: identity.hostName,
      home: config.home,
      role: v === "access" ? "access" : "projects",
    }))
    return { health: Effect.succeed(health), info }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
