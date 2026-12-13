import { Console, Effect, Layer } from "effect"
import { FetchHttpClient, HttpClient } from "effect/http"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig, serveArgs } from "../platform/ServerConfig.ts"
import type { ServeFlags } from "../platform/ServerConfig.ts"
import { StartupError } from "../platform/StartupError.ts"
import { installFromCli, keptEnv } from "../update/Service.ts"
import { Systemd } from "../update/Systemd.ts"
import { usingLayer } from "./common.ts"

export const install = (flags: ServeFlags) => {
  const args = serveArgs(flags)
  return Effect.gen(function* () {
    const config = yield* ServerConfig
    if (!Number.isInteger(args.port) || args.port <= 0 || args.port > 65535)
      return yield* new StartupError({ reason: "install-service needs the port the host is to listen on (--port N)" })
    if (config.exe === null) return yield* new StartupError({ reason: "run install-service through bin/huntaway, which the unit starts" })
    const spec = {
      exe: config.exe,
      args: ["serve", ...process.argv.slice(process.argv.indexOf("install-service") + 1)],
      env: keptEnv(config.huntawayEnv),
      shell: config.loginShell,
      port: args.port,
      cwd: config.cwd,
    }
    const http = yield* HttpClient.HttpClient
    const check = http.get(`http://127.0.0.1:${args.port}/api/health`).pipe(
      Effect.timeout("2 seconds"),
      Effect.as(true),
      Effect.orElseSucceed(() => false),
    )
    return yield* installFromCli(spec, check, (line) => Console.log(line)).pipe(Effect.mapError((e) => new StartupError({ reason: e.reason })))
  }).pipe(
    usingLayer(Layer.mergeAll(Systemd.layer, FetchHttpClient.layer).pipe(Layer.provideMerge(Proc.layer), Layer.provideMerge(ServerConfig.layerFrom(args)))),
  )
}
