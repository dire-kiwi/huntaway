import * as NodeServices from "@effect/platform-node/NodeServices"
import { SqliteClient } from "@effect/sql-sqlite-node"
import { assert, describe, it } from "@effect/vitest"
import { Context, Effect, FileSystem, Layer, Result, Schema } from "effect"
import { Base64 } from "effect/encoding"
import { SqlClient } from "effect/sql"
import { fakeDocker, fakeSpacesd, tempDir, TestBoard } from "@huntaway/testing"
import { Spaces } from "./Spaces.ts"
import { Teleport } from "./Teleport.ts"

const EXPIRY_MS = 1795219200000
const Cookies = Schema.fromJsonString(
  Schema.Array(Schema.Struct({ host_key: Schema.String, name: Schema.String, value: Schema.String, expires_utc: Schema.Finite, samesite: Schema.Finite })),
)

const firefoxProfile = (home: string) =>
  Effect.scoped(
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const root = `${home}/.config/mozilla/firefox`
      yield* fs.makeDirectory(`${root}/abcd.default-release`, { recursive: true })
      yield* fs.writeFileString(`${root}/profiles.ini`, "[Profile0]\nName=default-release\nIsRelative=1\nPath=abcd.default-release\nDefault=1\n")
      const sql = Context.get(yield* Layer.build(SqliteClient.layer({ filename: `${root}/abcd.default-release/cookies.sqlite` })), SqlClient.SqlClient)
      yield* sql`PRAGMA user_version = 17`
      yield* sql`CREATE TABLE moz_cookies (id INTEGER PRIMARY KEY, originAttributes TEXT NOT NULL DEFAULT '', name TEXT, value TEXT, host TEXT, path TEXT, expiry INTEGER, lastAccessed INTEGER, creationTime INTEGER, isSecure INTEGER, isHttpOnly INTEGER, sameSite INTEGER)`
      yield* sql`INSERT INTO moz_cookies (originAttributes, name, value, host, path, expiry, isSecure, isHttpOnly, sameSite) VALUES
        ('', 'sid', 'ex-secret', '.example.com', '/', ${EXPIRY_MS}, 1, 1, 256),
        ('', 'session', 'dev-secret', 'localhost', '/', ${EXPIRY_MS}, 0, 1, 1),
        ('^partitionKey=%28https%2Cother.example%29', 'sid', 'third-party', '.example.com', '/', ${EXPIRY_MS}, 1, 1, 0),
        ('^userContextId=2', 'sid', 'work-account', '.example.com', '/', ${EXPIRY_MS}, 1, 1, 0),
        ('', 'aws-sid', 'aws-secret', 'sts.amazonaws.com', '/', ${EXPIRY_MS}, 1, 1, 0),
        ('', 'bucket', 'bucket-secret', 'mybucket.s3.amazonaws.com', '/', ${EXPIRY_MS}, 1, 1, 0)`
    }).pipe(Effect.orDie),
  )

const tarFile = (tar: Uint8Array, name: string): string | null => {
  const dec = new TextDecoder()
  for (let at = 0; at + 512 <= tar.length;) {
    const header = tar.subarray(at, at + 512)
    const entry = dec.decode(header.subarray(0, 100)).replace(/\0.*$/su, "")
    if (entry === "") return null
    const size = Number.parseInt(dec.decode(header.subarray(124, 136)).replace(/\0.*$/su, "").trim(), 8)
    if (entry === name) return dec.decode(tar.subarray(at + 512, at + 512 + size))
    at += 512 + Math.ceil(size / 512) * 512
  }
  return null
}

describe("Teleport", () => {
  it.effect(
    "reads Firefox from the config folder, ms expiries and unset SameSite; sends what sites lists, localhost included",
    () =>
      Effect.gen(function* () {
        const home = yield* tempDir
        yield* firefoxProfile(home)
        const [docker, spacesd] = [yield* fakeDocker, yield* fakeSpacesd]
        yield* docker.setSpacesdPort(spacesd.port)
        yield* Effect.gen(function* () {
          const teleport = yield* Teleport
          const firefox = (yield* teleport.sources).find((s) => s.key === "firefox")
          assert.deepStrictEqual(firefox?.profiles, [{ id: "abcd.default-release", label: "default-release" }])
          const listed = yield* teleport.sites("firefox", "abcd.default-release")
          const gotSites = listed.sites.map((s) => [s.site, s.cookie_count]).toSorted((a, b) => String(a[0]).localeCompare(String(b[0])))
          assert.deepStrictEqual(gotSites, [
            ["amazonaws.com", 1],
            ["example.com", 1],
            ["localhost", 1],
            ["mybucket.s3.amazonaws.com", 1],
          ])

          const spaces = yield* Spaces
          const made = yield* spaces.create({ name: "Fox" })
          yield* spaces.settled(made.id)
          const wide = yield* Effect.flip(teleport.bring({ id: made.id, browser: "firefox", profile: "abcd.default-release", sites: ["com"] }))
          assert.deepStrictEqual([wide._tag, spacesd.teleports.length], ["Invalid", 0])

          const r = yield* teleport.bring({
            id: made.id,
            browser: "firefox",
            profile: "abcd.default-release",
            sites: ["example.com", "localhost", "amazonaws.com"],
          })
          assert.strictEqual(r.import.app, "firefox")
          const cookies = yield* Schema.decodeUnknownEffect(Cookies)(tarFile(spacesd.teleports[0]?.bundle ?? new Uint8Array(), "cookies.json")).pipe(
            Effect.orDie,
          )
          const sid = cookies.find((c) => c.name === "sid")
          assert.isTrue(Math.abs((sid?.expires_utc ?? 0) - (EXPIRY_MS * 1000 + 11644473600 * 1_000_000)) <= 4, String(sid?.expires_utc))
          assert.deepStrictEqual([sid?.samesite, cookies.find((c) => c.name === "session")?.samesite], [-1, 1])
          assert.deepStrictEqual(cookies.map((c) => c.host_key).toSorted(), [".example.com", "localhost", "sts.amazonaws.com"])
          assert.strictEqual(new TextDecoder().decode(Result.getOrElse(Base64.decode(sid?.value ?? ""), () => new Uint8Array())), "ex-secret")
        }).pipe(Effect.provide(TestBoard({ dockerBin: docker.bin, home, configHome: `${home}/.config` })))
      }).pipe(Effect.provide(NodeServices.layer)),
    30_000,
  )
})
