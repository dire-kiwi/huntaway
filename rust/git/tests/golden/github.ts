// The TypeScript github area's answers, for tests/golden_github.rs: reads a list of questions on stdin and prints the
// answers as JSON, in order. `pure` questions go to apps/server/src/github's plain functions (the gh tools' commands,
// targets, a pull request read from GitHub's answer, what's news, logs, the merged watcher's query); `gh` questions to
// `Gh` (`run`, `gh`, `shellEnv`, `fetchEnv`) over the gh the input names, with the server's configuration it gives.
// Node runs it as it is (it strips the types).
//
//   node rust/git/tests/golden/github.ts < input.json

import { Effect, Layer, Result } from "../../../../apps/server/node_modules/effect/dist/index.js"
import { SecureRandom } from "../../../../apps/server/node_modules/effect/dist/crypto/index.js"
import * as NodeServices from "../../../../apps/server/node_modules/@effect/platform-node/dist/NodeServices.js"
import { parseAccount } from "../../../../packages/shared/src/index.ts"
import { Git } from "../../../../apps/server/src/git/Git.ts"
import { Gh } from "../../../../apps/server/src/github/Gh.ts"
import { clip, command, merges, prFromUrl } from "../../../../apps/server/src/github/gh/commands.ts"
import { approvedByReviews } from "../../../../apps/server/src/github/PullRequests.ts"
import { boardChecks, logTail, toldFailures } from "../../../../apps/server/src/github/prWatch/failed.ts"
import { statesOf, statesQuery } from "../../../../apps/server/src/github/prWatch/merged.ts"
import { compare, note, parsePr, summary, unreadable, withThreads, nextThreads } from "../../../../apps/server/src/github/prWatch/pr.ts"
import { parseTarget, previewFor, targetKey, targetLabel, targetOfUrl } from "../../../../apps/server/src/github/prWatch/target.ts"
import { DataDir } from "../../../../apps/server/src/platform/DataDir.ts"
import { ServerConfig } from "../../../../apps/server/src/platform/ServerConfig.ts"

// Effect's logs (warnings for a fetch without credentials) go to stderr: stdout is the answers'.
console.log = (...a) => console.error(...a)
console.info = console.log
console.warn = console.log

const chunks = []
for await (const c of process.stdin) chunks.push(c)
const input = JSON.parse(Buffer.concat(chunks).toString("utf8"))

const result = (r) => (Result.isSuccess(r) ? { ok: r.success } : { err: r.failure })

const pure = (q) => {
  switch (q.fn) {
    case "command":
      return result(command(q.tool, q.args))
    case "merges":
      return merges(q.tool, q.args, JSON.stringify(q.args))
    case "prFromUrl":
      return prFromUrl(q.url)
    case "clip":
      return clip(q.text)
    case "parseTarget": {
      const t = parseTarget(q.given, q.def)
      return Result.isSuccess(t) ? { ok: { ...t.success, key: targetKey(t.success), label: targetLabel(t.success) } } : { err: t.failure }
    }
    case "targetOfUrl":
      return targetOfUrl(q.url)
    case "previewFor":
      return previewFor(q.template, q.url)
    case "parsePr":
      return result(parsePr(q.answer))
    case "summary": {
      const pr = parsePr(q.answer)
      return Result.isSuccess(pr) ? summary(pr.success) : null
    }
    case "compare": {
      const pr = parsePr(q.answer)
      return Result.isSuccess(pr) ? compare(q.seen, pr.success, q.events, q.waiting) : null
    }
    case "toldFailures": {
      const pr = parsePr(q.answer)
      return Result.isSuccess(pr) ? toldFailures(q.row, pr.success) : null
    }
    case "boardChecks": {
      const pr = parsePr(q.answer)
      return Result.isSuccess(pr) ? boardChecks(q.url, pr.success.head, pr.success.checks, q.now) : null
    }
    case "withThreads":
      return { next: nextThreads(q.answer), merged: result(withThreads(q.answer, q.page)) }
    case "logTail":
      return logTail(q.raw)
    case "statesQuery":
      return statesQuery(q.targets)
    case "statesOf":
      return result(statesOf(q.answer, q.n))
    case "approvedByReviews":
      return approvedByReviews(q.pr)
    case "unreadable":
      return unreadable(q.label, q.number, q.url, q.times, q.error)
    case "note":
      return note(q.news)
    default:
      throw new Error(`unknown question ${q.fn}`)
  }
}

const config = input.config ?? {}
const services = Gh.layer.pipe(
  Layer.provideMerge(Git.layer),
  Layer.provideMerge(
    Layer.mergeAll(
      Layer.succeed(ServerConfig, {
        agentEnv: config.agentEnv ?? {},
        home: config.home ?? "/",
        ghBin: config.ghBin ?? "gh",
        cacheDir: config.cacheDir ?? "/tmp",
        path: config.path ?? process.env["PATH"] ?? "",
        exe: config.exe ?? null,
        sshConfig: "/dev/null",
      }),
      Layer.succeed(DataDir, DataDir.make(config.dataDir ?? "/tmp")),
      SecureRandom.layerWebCrypto,
    ),
  ),
  Layer.provideMerge(NodeServices.layer),
)

const ask = (q) =>
  Effect.gen(function* () {
    const gh = yield* Gh
    const refused = (e) => Effect.succeed({ refused: e.message })
    switch (q.op) {
      case "run":
        return yield* gh
          .run(q.tool, q.args, {
            cwd: q.cwd ?? null,
            account: q.account === undefined || q.account === null ? null : parseAccount(q.account),
            mergeGate: Effect.succeed(q.gate ?? null),
          })
          .pipe(Effect.catch(refused))
      case "gh":
        return yield* gh
          .gh(q.args, { cwd: q.cwd, account: q.account ?? null, repo: q.repo ?? null, ...(q.timeoutMs === undefined ? {} : { timeout: q.timeoutMs }) })
          .pipe(Effect.catch(refused))
      case "shellEnv":
        return yield* gh.shellEnv(q.account ?? null).pipe(Effect.catch(refused))
      case "fetchEnv":
        return yield* gh.fetchEnv(q.cwd, q.account ?? null, q.url)
      default:
        throw new Error(`unknown op ${q.op}`)
    }
  })

// One `Gh` for every question, as the server has (gh's help is read once).
const answers = await Effect.runPromise(
  Effect.forEach(input.ask, (q) => (q.fn !== undefined ? Effect.sync(() => pure(q)) : ask(q)), { concurrency: 1 }).pipe(Effect.provide(services)),
)
process.stdout.write(JSON.stringify(answers))
