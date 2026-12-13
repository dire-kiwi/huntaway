import { Config, Console, Context, Effect, FileSystem, Layer, Path, Schedule, Schema } from "effect"
import type { Option } from "effect"
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http"
import { RpcClient } from "effect/rpc"
import { HostRpcGroup } from "@huntaway/contracts"
import { cliFail, resolveDataDir } from "./common.ts"
import { httpRpcClientLayer } from "./rpc.ts"

const Line = Schema.fromJsonString(Schema.Struct({ info: Schema.Unknown, port: Schema.Int, started: Schema.Boolean, token: Schema.String }))
const fail = (reason: string) => cliFail("huntaway ssh-host", reason)

export const sshHostMain = ({ port, dataDir: dataDirGiven }: { readonly port: number; readonly dataDir: Option.Option<string> }) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const original = yield* Config.String("SSH_ORIGINAL_COMMAND").pipe(Config.withDefault(""))
    const dataDir = yield* resolveDataDir(dataDirGiven)
    const base = `http://127.0.0.1:${port}`
    const http = Context.get(yield* Layer.build(FetchHttpClient.layer), HttpClient.HttpClient)
    const healthy = http.execute(HttpClientRequest.get(`${base}/api/health`)).pipe(
      Effect.timeout("3 seconds"),
      Effect.flatMap((r) => (r.status >= 200 && r.status < 300 ? Effect.void : Effect.fail("unhealthy"))),
    )
    const up = original === "link" ? healthy : healthy.pipe(Effect.retry({ schedule: Schedule.spaced("250 millis") }), Effect.timeout("15 seconds"))
    yield* up.pipe(
      Effect.catch(() =>
        fail(
          `no host is running on port ${port}: start one on this machine (\`huntaway install-service --host 127.0.0.1 --port ${port}\` runs it as a user service)`,
        ),
      ),
    )
    const token = yield* fs.readFileString(path.join(dataDir, "auth_token")).pipe(
      Effect.map((text) => text.trim()),
      Effect.catch(() => fail(`no auth_token in ${dataDir}`)),
    )
    const info = yield* Effect.scoped(
      Effect.gen(function* () {
        const client = yield* RpcClient.make(HostRpcGroup, { flatten: true }).pipe(Effect.provideContext(yield* Layer.build(httpRpcClientLayer(base, token))))
        return yield* client("host.info", undefined)
      }),
    ).pipe(Effect.catch(() => fail(`the host on port ${port} didn't accept the token in ${dataDir}`)))
    yield* Console.log(yield* Schema.encodeEffect(Line)({ info, port, started: false, token }).pipe(Effect.orDie))
  }).pipe(Effect.scoped)
