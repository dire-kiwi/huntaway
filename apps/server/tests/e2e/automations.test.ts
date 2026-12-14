import { assert, describe } from "@effect/vitest"
import { expandTask, isCompactSnapshot } from "@huntaway/contracts"
import { Effect, FileSystem, Stream } from "effect"
import { HttpClient, HttpClientRequest } from "effect/http"
import { httpClient, itLiveHttp, startServer, withSocket } from "./helpers.ts"

describe("webhooks over HTTP", () => {
  itLiveHttp(
    "a delivery to an automation's URL makes its task; a wrong token or a big body is turned away",
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const { port, token } = yield* startServer(["--no-agents"])
      const repo = yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-e2e-repo-" })
      const http = yield* httpClient(port, token)
      const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
      const project = yield* http["projects.create"]({ project: { profile_id: profile.id, repo_path: repo, name: "Web" } })
      const a = yield* http["automations.create"]({
        project_id: project.id,
        automation: { name: "Triage", trigger: { kind: "webhook" }, action: { kind: "create_task", title: "Issue: {{body.title}}" } },
      })
      assert.isString(a.hook_path)
      const client = yield* HttpClient.HttpClient
      const post = (path: string, body: string) =>
        client
          .execute(HttpClientRequest.post(`http://127.0.0.1:${port}${path}`).pipe(HttpClientRequest.bodyText(body, "application/json")))
          .pipe(Effect.flatMap((r) => Effect.map(r.json, (json) => ({ status: r.status, json }))))

      const answered = yield* post(a.hook_path ?? "", `{"title": "Login broken"}`)
      assert.strictEqual(answered.status, 202)
      assert.deepInclude(answered.json, { status: "running" })
      assert.strictEqual((yield* post(`${a.hook_path ?? ""}x`, "{}")).status, 404)
      assert.strictEqual((yield* post(a.hook_path ?? "", `{"pad": "${"x".repeat(1 << 20)}"}`)).status, 413)

      const made = yield* withSocket(port, token, (watch) =>
        watch["board.watch"]({}).pipe(
          Stream.flatMap((m) =>
            Stream.fromIterable(m.type === "snapshot" ? (isCompactSnapshot(m) ? m.tasks.map(expandTask) : m.tasks) : m.type === "task" ? [m.task] : []).pipe(
              Stream.filter((t) => t.title.startsWith("Issue:")),
            ),
          ),
          Stream.runHead,
        ),
      )
      assert.strictEqual(made._tag === "Some" ? made.value.title : null, "Issue: Login broken")
      assert.lengthOf((yield* http["automations.runs"]({ id: a.id })).runs, 1)
    }),
  )
})
