import { Context, Effect, Layer } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { Git } from "../git/Git.ts"
import { lines } from "../git/paths.ts"
import * as remote from "../git/worktree/remote.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"

export type { Github } from "../git/worktree/remote.ts"
export { isGithubCom, remoteRepo } from "../git/worktree/remote.ts"

export class GithubRemote extends Context.Service<GithubRemote>()("huntaway-server/github/GithubRemote", {
  make: Effect.gen(function* () {
    const git = yield* Git
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const config = yield* ServerConfig

    const ssh = Effect.fnUntraced(function* (host: string) {
      const args = [...(config.sshConfig === null ? [] : ["-F", config.sshConfig]), "-G", "--", host]
      const out = yield* spawner.string(ChildProcess.make("ssh", args, { env: config.agentEnv, extendEnv: true, stdin: "ignore", stderr: "ignore" })).pipe(
        Effect.timeoutOrElse({ duration: "5 seconds", orElse: () => Effect.succeed(null) }),
        Effect.orElseSucceed(() => null),
      )
      if (out === null) return host
      const name = lines(out)
        .find((l) => l.startsWith("hostname "))
        ?.slice("hostname ".length)
        .trim()
        .toLowerCase()
      return name === undefined || name === "" ? host : name
    })

    return {
      github: (repo: string, base: string | null) => remote.github(git, ssh, repo, base),
      pushRepo: (repo: string, base: string | null) => remote.pushRepo(git, ssh, repo, base),
      pushRemote: (repo: string, base: string | null) => remote.pushRemote(git, repo, base),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
