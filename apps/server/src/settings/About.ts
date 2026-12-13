import { Config, Context, Effect, FileSystem, Layer } from "effect"
import { Capability, PROTOCOL } from "@huntaway/contracts"
import type { Health, HostInfo } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Identity } from "../platform/Identity.ts"
import { onPath } from "../platform/onPath.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { SettingsRepo } from "./SettingsRepo.ts"

export interface AboutShape {
  /** `public.health` and `GET /api/health`: part of the stable core. */
  readonly health: Effect.Effect<Health>
  /** `host.info`. */
  readonly info: Effect.Effect<HostInfo>
}

/** What this host says of itself. */
export class About extends Context.Service<About, AboutShape>()("huntaway-server/settings/About") {
  static readonly make = Effect.gen(function* () {
    const identity = yield* Identity
    const config = yield* ServerConfig
    const dataDir = yield* DataDir
    const settings = yield* SettingsRepo
    const capabilities: ReadonlyArray<string> = [
      Capability.settingsSync,
      Capability.mesh,
      Capability.devicePairing,
      Capability.images,
      Capability.projectAssistants,
    ]
    // The commit it runs: a checkout's HEAD when it started, else the release's or the deployment's (`ServerConfig`).
    const proc = yield* Proc
    const head =
      config.sourceDir === null
        ? null
        : yield* proc.run("git", ["rev-parse", "HEAD"], { cwd: config.sourceDir }).pipe(
            Effect.map((r) => (r.code === 0 && r.stdout.trim() !== "" ? r.stdout.trim() : null)),
            Effect.orElseSucceed(() => null),
          )
    const commit = head ?? config.commit
    // How it updates when a hub asks: its checkout, else the releases it follows.
    const updatesFrom = config.sourceDir !== null ? "checkout" : config.releaseRepo !== null ? "releases" : null
    const health: Health = { ok: true, host_id: identity.hostId, name: identity.hostName, version: config.version, protocol: PROTOCOL, capabilities, commit }
    const fs = yield* FileSystem.FileSystem
    const path = yield* Config.String("PATH").pipe(Config.withDefault(""))
    // Codex runs where its CLI is installed (5.2): looked for once, as the server starts.
    const codex = yield* onPath(fs, path, config.codexBin)
    // HE-69: and an ACP agent where Antigravity's is (a config's own command line isn't looked for).
    const acp = yield* onPath(fs, path, "agy") // agents/acp/spec.ts' DEFAULT_ACP_PROGRAM (agents/ is below this area)
    const clis = ["claude", ...(codex ? ["codex"] : []), ...(acp ? ["acp"] : [])]
    const infoWith = (role: "projects" | "access"): HostInfo => ({
      host_id: identity.hostId,
      host_name: identity.hostName,
      build_id: config.commit ?? config.version,
      version: config.version,
      protocol: PROTOCOL,
      capabilities,
      read_only: false,
      commit,
      updates_from: updatesFrom,
      // It runs agents unless started with --no-agents (the old `can_run_agents`): Claude Code, and Codex where its CLI
      // is installed. The web app offers Start, and starts a fresh task moved into In progress, only where this is true.
      agents: !config.noAgents,
      agent_clis: config.noAgents ? [] : clis,
      data_dir: dataDir.root,
      hostname: identity.hostName,
      home: config.home,
      // What it is for is a setting (HE-46), read each time.
      role,
    })
    const info = Effect.map(settings.get("host_role"), (v) => infoWith(v === "access" ? "access" : "projects"))
    return About.of({ health: Effect.succeed(health), info })
  })

  static readonly layer = Layer.effect(About, About.make)
}
