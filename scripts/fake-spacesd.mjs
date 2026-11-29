#!/usr/bin/env node
// packages/testing's fake spacesd (src/fakeSpacesd.ts: a Space's health check, a viewer ticket `v1.tick`, Cua Driver's
// `/mcp` with a few tools and one scripted browser tab, and teleports) as a process of its own, for test servers
// (HE-141): `test-server.sh --fake-docker` gives every Space's spacesd port as $HUNTAWAY_FAKE_SPACESD_PORT, and the
// diff scripts' --fake-docker start one of these for both hosts. It never touches a desktop.
//
//   node scripts/fake-spacesd.mjs      # prints `port <n>` once it listens, then serves until it is stopped

import { createRequire } from "node:module"
import { fileURLToPath, pathToFileURL } from "node:url"

const testing = fileURLToPath(new URL("../packages/testing/", import.meta.url))
const effectPath = createRequire(`${testing}package.json`).resolve("effect")
const { Effect } = await import(pathToFileURL(effectPath).href)
const { fakeSpacesd } = await import(pathToFileURL(`${testing}src/fakeSpacesd.ts`).href)

await Effect.runPromise(
  Effect.scoped(
    Effect.gen(function* () {
      const fake = yield* fakeSpacesd
      process.stdout.write(`port ${fake.port}\n`)
      yield* Effect.never
    }),
  ),
)
