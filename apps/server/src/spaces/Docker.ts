import { Context, Effect, Layer, Schema } from "effect"
import type { Duration } from "effect"
import { Proc } from "../platform/Proc.ts"
import type { ProcResult } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { cname, LABEL, parseInspect, parseStatusLines } from "./containers.ts"
import type { Inspected } from "./containers.ts"

export class DockerError extends Schema.TaggedError<DockerError, { readonly brand: unique symbol }>()("DockerError", { reason: Schema.String }) {}
export type Listed = { readonly container: Inspected; readonly status: string | null }
const said = (r: ProcResult) => (r.stderr.trim() === "" ? r.stdout : r.stderr).trim().split("\n").slice(-3).join(" / ").slice(0, 400)

export class Docker extends Context.Service<Docker>()("huntaway-server/spaces/Docker", {
  make: Effect.gen(function* () {
    const proc = yield* Proc
    const bin = (yield* ServerConfig).dockerBin
    const docker = (args: ReadonlyArray<string>, options: { readonly timeout?: Duration.Input; readonly stdin?: string } = {}) =>
      proc
        .run(bin, args, { timeout: options.timeout ?? "60 seconds", ...(options.stdin === undefined ? {} : { stdin: options.stdin }) })
        .pipe(Effect.mapError((e) => new DockerError({ reason: `docker ${args[0] ?? ""}: ${e.reason}` })))
    const ok = (args: ReadonlyArray<string>, options?: { readonly timeout?: Duration.Input; readonly stdin?: string }) =>
      docker(args, options).pipe(
        Effect.filterOrFail(
          (r) => r.code === 0,
          (r) => new DockerError({ reason: `docker ${args[0] ?? ""}: ${said(r)}` }),
        ),
      )
    const inspectAll = (names: ReadonlyArray<string>) =>
      names.length === 0 ? Effect.succeed([]) : Effect.map(docker(["inspect", ...names]), (r) => parseInspect(r.stdout))

    return {
      version: docker(["version", "--format", "{{.Server.Version}}"], { timeout: "15 seconds" }).pipe(
        Effect.map((r) => (r.code === 0 && r.stdout.trim() !== "" ? { version: r.stdout.trim() } : { reason: said(r) || "Docker isn't running" })),
        Effect.catch((e) => Effect.succeed({ reason: e.reason })),
      ),
      list: Effect.fn("Docker.list")(function* (hostId: string) {
        const statuses = parseStatusLines(
          (yield* ok(["ps", "--all", "--no-trunc", "--filter", `label=${LABEL.host}=${hostId}`, "--format", "{{.Names}}\t{{.Status}}"])).stdout,
        )
        return (yield* inspectAll([...statuses.keys()])).map((container): Listed => ({ container, status: statuses.get(cname(container)) ?? null }))
      }),
      inspect: (name: string) => Effect.map(inspectAll([name]), (found) => found[0] ?? null),
      imageExists: (ref: string) => Effect.map(docker(["image", "inspect", "--format", "{{.Id}}", ref]), (r) => r.code === 0),
      pull: (ref: string) => Effect.asVoid(ok(["pull", "--quiet", ref], { timeout: "60 minutes" })),
      build: (tag: string, dockerfile: string) => Effect.asVoid(ok(["build", "--quiet", "--tag", tag, "-"], { stdin: dockerfile, timeout: "30 minutes" })),
      run: (args: ReadonlyArray<string>) => Effect.map(ok(args, { timeout: "2 minutes" }), (r) => r.stdout.trim()),
      start: (name: string) => Effect.asVoid(ok(["start", name])),
      stop: (name: string) => Effect.asVoid(ok(["stop", "--time", "10", name], { timeout: "45 seconds" })),
      remove: (name: string) => Effect.asVoid(ok(["rm", "--force", "--volumes", name])),
      exec: (name: string, user: string, argv: ReadonlyArray<string>, options?: { readonly stdin?: string; readonly timeout?: Duration.Input }) =>
        docker(["exec", ...(options?.stdin === undefined ? [] : ["--interactive"]), "--user", user, name, ...argv], options),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
