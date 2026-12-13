import { SqliteClient } from "@effect/sql-sqlite-node"
import { Clock, Context, DateTime, Effect, FileSystem, Layer, Option, Schema } from "effect"
import { Cipher, Digest, Kdf, SecureRandom } from "effect/crypto"
import { HttpClient } from "effect/http"
import { SqlClient } from "effect/sql"
import type { SqlError } from "effect/sql"
import { Invalid, NotFound, Timestamp, Unavailable } from "@huntaway/contracts"
import type { BringResult, BringSignIns, BrowserSource, TeleportImport, TeleportSite, TeleportSites, WipeAfter } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Spaces } from "./Spaces.ts"
import { postGrpc } from "./spacesd.ts"
import { TeleportRepo } from "./TeleportRepo.ts"
import { CATALOG, catalogFor, chromiumProfiles, firefoxProfiles, rootsOf } from "./teleport/browsers.ts"
import type { BrowserCatalog } from "./teleport/browsers.ts"
import { manifestValue, signInEntries, tar } from "./teleport/bundle.ts"
import type { CookieRow } from "./teleport/bundle.ts"
import { decryptValue, deriveKey, DIGEST_VERSION, secretToolArgs, V10_PASSWORD, versionOf } from "./teleport/chromiumCrypto.ts"
import { storageItems, storageOrigins } from "./teleport/chromiumStorage.ts"
import type { StorageFile } from "./teleport/chromiumStorage.ts"
import { isIdentityProvider, looksSignedIn, normalizeHost, originHost, siteOf } from "./teleport/sites.ts"
import * as wire from "./teleport/wire.ts"

const CookieRead = Schema.Struct({
  host_key: Schema.String,
  name: Schema.String,
  encrypted_value: Schema.Uint8Array,
  value: Schema.String,
  path: Schema.String,
  expires_utc: Schema.String,
  is_secure: Schema.Finite,
  is_httponly: Schema.Finite,
  samesite: Schema.Finite,
})
type CookieRead = typeof CookieRead.Type
const decodeCookies = Schema.decodeUnknownOption(Schema.Array(CookieRead))
const decodeMeta = Schema.decodeUnknownOption(Schema.Array(Schema.Struct({ value: Schema.String })))
const decodeCount = Schema.decodeUnknownOption(Schema.Array(Schema.Struct({ n: Schema.Finite })))
const encodeJson = Schema.encodeOption(Schema.fromJsonString(Schema.Unknown))
const encoder = new TextEncoder()
const encodeBytes = (value: unknown): Uint8Array => encoder.encode(Option.getOrElse(encodeJson(value), () => "null"))
const CHROME_EPOCH_MICROS = 11644473600 * 1_000_000
export const sameSiteOf = (n: number): number => (n === 0 || n === 1 || n === 2 ? n : -1)
export const FIREFOX_MS_EXPIRY = 16
const toCookieRow = (c: CookieRead, value: Uint8Array, expires_utc = Number(c.expires_utc)): CookieRow => ({
  host_key: c.host_key,
  name: c.name,
  value,
  path: c.path,
  expires_utc,
  is_secure: c.is_secure !== 0,
  is_httponly: c.is_httponly !== 0,
  samesite: sameSiteOf(c.samesite),
})
export const firefoxCookie = (c: CookieRead, schema: number): CookieRow => {
  const expiry = Number(c.expires_utc)
  const seconds = schema >= FIREFOX_MS_EXPIRY ? expiry / 1000 : expiry
  return toCookieRow(c, encoder.encode(c.value), expiry === 0 ? 0 : Math.round(seconds * 1_000_000) + CHROME_EPOCH_MICROS)
}
export const CLOSE_BROWSER = `p='chrome|chromium|chromium-browse|firefox|firefox-bin|firefox-esr'\npgrep -x "$p" >/dev/null || exit 0\npkill -TERM -x "$p"\nfor i in $(seq 1 20); do pgrep -x "$p" >/dev/null || exit 0; sleep 0.5; done\npkill -KILL -x "$p"\nfor i in $(seq 1 10); do pgrep -x "$p" >/dev/null || exit 0; sleep 0.5; done\nexit 3`
const profileDir = (root: string, profile: string): string => (profile.startsWith("/") ? profile : `${root}/${profile}`)
const wipeAfterMs = (when: WipeAfter | undefined, now: number): number => (when === "hour" ? now + 3600_000 : when === "day" ? now + 86400_000 : 0)
const unavailable = (reason: string) => new Unavailable({ what: "teleport", reason })

const siteListFrom = (rows: ReadonlyArray<CookieRead>, files: ReadonlyArray<StorageFile>): ReadonlyArray<TeleportSite> => {
  const byDomain = new Map<string, { names: Array<string>; cookies: number; storage: number }>()
  const bump = (host: string) => {
    const site = siteOf(host)
    let g = byDomain.get(site)
    if (g === undefined) byDomain.set(site, (g = { names: [], cookies: 0, storage: 0 }))
    return g
  }
  for (const c of rows) {
    const g = bump(c.host_key)
    g.cookies += 1
    g.names.push(c.name)
  }
  for (const o of storageOrigins(files)) {
    const h = originHost(o)
    if (h !== "") bump(h).storage += 1
  }
  return [...byDomain.entries()]
    .map(([site, g]): TeleportSite => ({
      site,
      cookie_count: g.cookies,
      storage_count: g.storage,
      signed_in: looksSignedIn(g.names) && !isIdentityProvider(site),
      identity_provider: isIdentityProvider(site),
    }))
    .toSorted((a, b2) => (a.signed_in === b2.signed_in ? b2.cookie_count - a.cookie_count : a.signed_in ? -1 : 1))
}

export class Teleport extends Context.Service<Teleport>()("huntaway-server/spaces/Teleport", {
  make: Effect.gen(function* () {
    const spaces = yield* Spaces
    const repo = yield* TeleportRepo
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const proc = yield* Proc
    const http = yield* HttpClient.HttpClient
    const random = yield* SecureRandom.SecureRandom
    const kdf = yield* Kdf.Kdf
    const cipher = yield* Cipher.Cipher
    const digest = yield* Digest.Digest

    const readText = (path: string) => fs.readFileString(path).pipe(Effect.orElseSucceed(() => null))
    const exists = (path: string) => fs.exists(path).pipe(Effect.orElseSucceed(() => false))
    const mtime = (p: string) =>
      fs.stat(p).pipe(
        Effect.map((s) => Option.match(s.mtime, { onNone: () => 0, onSome: (d) => d.getTime() })),
        Effect.orElseSucceed(() => -1),
      )
    const hasCookies = Effect.fnUntraced(function* (b: BrowserCatalog, dir: string) {
      for (const f of b.kind === "firefox" ? [`${dir}/cookies.sqlite`] : [`${dir}/Cookies`, `${dir}/Network/Cookies`]) if (yield* exists(f)) return true
      return false
    })
    const profilesOf = Effect.fnUntraced(function* (b: BrowserCatalog) {
      for (const root of rootsOf(b, config.home, config.configHome)) {
        if (!(yield* exists(root))) continue
        const listed =
          b.kind === "firefox" ? firefoxProfiles(yield* readText(`${root}/profiles.ini`)) : chromiumProfiles(yield* readText(`${root}/Local State`))
        const profiles = yield* Effect.filter(listed, (p) => hasCookies(b, profileDir(root, p.id)), { concurrency: 1 })
        if (profiles.length > 0) return { root, profiles }
      }
      return null
    })
    const resolve = Effect.fnUntraced(function* (browser: string, profile: string) {
      const b = catalogFor(browser)
      if (b === null) return yield* new Invalid({ field: "browser", reason: `no browser ${browser}` })
      const found = yield* profilesOf(b)
      if (found === null || !found.profiles.some((p) => p.id === profile)) return yield* new NotFound({ what: "browser profile", id: `${browser}/${profile}` })
      const dir = profileDir(found.root, profile)
      if (!(yield* exists(dir))) return yield* new NotFound({ what: "browser profile", id: `${browser}/${profile}` })
      return { b, dir }
    })
    const cookieRows = (b: BrowserCatalog, dir: string) =>
      Effect.scoped(
        Effect.gen(function* () {
          const dbPath =
            b.kind === "firefox"
              ? `${dir}/cookies.sqlite`
              : (yield* mtime(`${dir}/Network/Cookies`)) > (yield* mtime(`${dir}/Cookies`))
                ? `${dir}/Network/Cookies`
                : `${dir}/Cookies`
          if (!(yield* exists(dbPath))) return { rows: [] as ReadonlyArray<CookieRead>, version: 0 }
          const copy = `${yield* fs.makeTempDirectoryScoped()}/db.sqlite`
          yield* Effect.orDie(fs.copyFile(dbPath, copy))
          for (const suffix of ["-wal", "-shm"]) yield* Effect.ignore(fs.copyFile(`${dbPath}${suffix}`, `${copy}${suffix}`))
          const sql = Context.get(yield* Layer.build(SqliteClient.layer({ filename: copy, readonly: false })), SqlClient.SqlClient)
          const readRows: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError> = b.kind === "firefox"
            ? sql`SELECT host AS host_key, name, CAST('' AS BLOB) AS encrypted_value, value, path, CAST(expiry AS TEXT) AS expires_utc, isSecure AS is_secure, isHttpOnly AS is_httponly, sameSite AS samesite FROM moz_cookies WHERE originAttributes = ''`
            : Effect.flatMap(sql`SELECT count(*) AS n FROM pragma_table_info('cookies') WHERE name = 'top_frame_site_key'`, (r) => {
                const cols = sql.literal(
                  "host_key, name, encrypted_value, CAST(value AS TEXT) AS value, path, CAST(expires_utc AS TEXT) AS expires_utc, is_secure, is_httponly, samesite",
                )
                return Option.getOrElse(decodeCount(r), () => [])[0]?.n === 1
                  ? sql`SELECT ${cols} FROM cookies WHERE top_frame_site_key = ''`
                  : sql`SELECT ${cols} FROM cookies`
              })
          const readMeta = (
            b.kind === "firefox"
              ? sql`SELECT CAST(user_version AS TEXT) AS value FROM pragma_user_version`
              : sql`SELECT CAST(value AS TEXT) AS value FROM meta WHERE key = 'version'`
          ).pipe(Effect.orElseSucceed(() => []))
          const [rows, meta] = yield* Effect.zip(readRows, readMeta)
          return { rows: Option.getOrElse(decodeCookies(rows), () => []), version: Number(Option.getOrElse(decodeMeta(meta), () => [])[0]?.value ?? "0") || 0 }
        }),
      ).pipe(Effect.orElseSucceed(() => ({ rows: [] as ReadonlyArray<CookieRead>, version: 0 })))

    const storageFiles = Effect.fnUntraced(function* (b: BrowserCatalog, dir: string) {
      const out: Array<StorageFile> = []
      const ldb = `${dir}/Local Storage/leveldb`
      if (b.kind === "firefox" || !(yield* exists(ldb))) return out
      for (const name of yield* fs.readDirectory(ldb).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))) {
        if (!(name.endsWith(".log") || name.endsWith(".ldb") || name.endsWith(".sst"))) continue
        const bytes = yield* fs.readFile(`${ldb}/${name}`).pipe(Effect.orElseSucceed(() => null))
        if (bytes !== null) out.push({ name, bytes })
      }
      return out
    })
    const decryptCookies = Effect.fnUntraced(function* (
      b: BrowserCatalog,
      read: { readonly rows: ReadonlyArray<CookieRead>; readonly version: number },
      wanted: ReadonlySet<string>,
    ) {
      const keep = read.rows.filter((c) => wanted.has(siteOf(c.host_key)))
      if (b.kind === "firefox") return { cookies: keep.map((c) => firefoxCookie(c, read.version)), appBound: 0, unread: 0 }
      const requireDigest = read.version >= DIGEST_VERSION
      let appBound = 0
      let unread = 0
      let v10: Cipher.Key | null = null
      let v11: Cipher.Key | null = null
      let v11Tried = false
      const cookies: Array<CookieRow> = []
      for (const c of keep) {
        if (c.encrypted_value.length === 0) {
          if (c.value !== "") cookies.push(toCookieRow(c, encoder.encode(c.value)))
          continue
        }
        const version = versionOf(c.encrypted_value)
        if (version === "v20") {
          appBound += 1
          continue
        }
        let key: Cipher.Key | null = null
        if (version === "v10") key = v10 ??= yield* deriveKey(kdf, V10_PASSWORD)
        else if (version !== null) {
          if (!v11Tried) {
            v11Tried = true
            const secret = b.keyring === null ? null : yield* proc.run("secret-tool", [...secretToolArgs(b.keyring)]).pipe(Effect.orElseSucceed(() => null))
            const value = secret !== null && secret.code === 0 ? secret.stdout.replace(/[\r\n]+$/u, "") : ""
            if (value !== "") v11 = yield* deriveKey(kdf, encoder.encode(value))
          }
          key = v11
        }
        const plain = key === null ? null : yield* decryptValue(cipher, digest, key, c.host_key, c.encrypted_value, requireDigest)
        if (plain === null) unread += 1
        else cookies.push(toCookieRow(c, plain))
      }
      return { cookies, appBound, unread }
    })
    const grpc = (port: number, token: string, path: string, body: Uint8Array) =>
      postGrpc(http, port, token, path, body).pipe(
        Effect.map((r): { readonly message: Uint8Array } | { readonly refused: string } => {
          const refused = wire.headerRefusal(r.headers)
          return refused !== null ? { refused } : r.status !== 200 ? { refused: `spacesd answered ${r.status}` } : wire.unframe(r.body)
        }),
        Effect.orElseSucceed((): { readonly refused: string } => ({ refused: "spacesd isn't answering" })),
      )

    return {
      sources: Effect.gen(function* () {
        const out: Array<BrowserSource> = []
        for (const b of CATALOG) {
          const found = yield* profilesOf(b)
          if (found !== null) out.push({ key: b.key, kind: b.kind, label: b.label, profiles: found.profiles })
        }
        return out
      }).pipe(Effect.withSpan("Teleport.sources")),
      sites: Effect.fn("Teleport.sites")(function* (browser: string, profile: string) {
        const { b, dir } = yield* resolve(browser, profile)
        return { browser, kind: b.kind, profile, sites: siteListFrom((yield* cookieRows(b, dir)).rows, yield* storageFiles(b, dir)) } satisfies TeleportSites
      }),
      bring: Effect.fn("Teleport.bring")(function* (input: BringSignIns) {
        const space = yield* spaces.find(input.id)
        const { b, dir } = yield* resolve(input.browser, input.profile)
        const read = yield* cookieRows(b, dir)
        const files = yield* storageFiles(b, dir)
        const listed = new Set(siteListFrom(read.rows, files).map((x) => x.site))
        const asked = [...new Set(input.sites.map(normalizeHost).filter((x) => x !== ""))]
        const strange = asked.filter((x) => !listed.has(x))
        if (strange.length > 0) return yield* new Invalid({ field: "sites", reason: `not sites of this profile: ${strange.join(", ")}` })
        const wanted = new Set(asked)
        if (wanted.size === 0) return yield* new Invalid({ field: "sites", reason: "pick at least one site" })
        const { port, token } = yield* spaces.endpoint(space.id)

        const manifestAnswer = yield* grpc(port, token, wire.GET_MANIFEST, wire.manifestRequest(b.app))
        if ("refused" in manifestAnswer) return yield* unavailable(`the Space's spacesd refused the teleport manifest (${manifestAnswer.refused})`)
        const manifest = wire.parseManifest(manifestAnswer.message)
        if (manifest === null || !manifest.supported)
          return yield* unavailable(`the Space can't take ${b.app} sign-ins${manifest === null ? "" : `: ${manifest.limitation}`}`)
        if (manifest.bundleVersion !== wire.BUNDLE_VERSION)
          return yield* unavailable(`the Space wants teleport bundle version ${manifest.bundleVersion}, and this server makes version ${wire.BUNDLE_VERSION}`)

        const { cookies, appBound, unread } = yield* decryptCookies(b, read, wanted)
        const storage = storageItems(files, new Set(storageOrigins(files).filter((o) => wanted.has(siteOf(originHost(o))))))
        const notes = [
          ...(appBound === 0 ? [] : [`${appBound} cookie${appBound === 1 ? "" : "s"} app-bound (v20), which only ${b.label} itself can read`]),
          ...(unread === 0
            ? []
            : [`${unread} cookie${unread === 1 ? "" : "s"} couldn't be decrypted (${b.label}'s Safe Storage key isn't in the keyring, or doesn't fit)`]),
        ]
        if (cookies.length === 0 && storage.length === 0)
          return yield* new Invalid({ field: "sites", reason: `nothing to send for those sites${notes.length === 0 ? "" : `: ${notes.join("; ")}`}` })
        if ((yield* spaces.bash(space.id, CLOSE_BROWSER, 30)).code !== 0)
          return yield* unavailable("The Space's browser didn't close, so its sign-ins weren't replaced. Close it in the Space and try again.")

        const parts = signInEntries(b.app, cookies, storage).map((e) => ({ path: e.path, mode: e.mode, bytes: encodeBytes(e.value) }))
        const sums = yield* Effect.forEach(parts, (f) => digest.digestHex(Digest.sha256, f.bytes), { concurrency: 1 })
        const bundle = tar([{ path: "manifest.json", mode: 0o644, bytes: encodeBytes(manifestValue(b.app, parts, sums)) }, ...parts])
        const sha = yield* digest.digestHex(Digest.sha256, bundle)
        const importId = Array.from(yield* random.randomBytes(12), (n) => n.toString(16).padStart(2, "0")).join("")
        const expiresMs = wipeAfterMs(input.wipe_after, yield* Clock.currentTimeMillis)

        let last: { readonly imported: ReadonlyArray<string>; readonly skipped: ReadonlyArray<string> } | null = null
        for (let offset = 0; offset < bundle.length || offset === 0;) {
          const end = Math.min(offset + wire.CHUNK_BYTES, bundle.length)
          const isLast = end >= bundle.length
          const ans = yield* grpc(
            port,
            token,
            wire.IMPORT_SESSION,
            wire.importRequest({
              importId,
              app: b.app,
              offset,
              data: bundle.subarray(offset, end),
              commit: isLast ? { sha256: sha, expiresAtMs: expiresMs } : null,
            }),
          )
          if ("refused" in ans) return yield* unavailable(`the Space's spacesd refused the sign-ins (${ans.refused})`)
          const parsed = wire.parseImport(ans.message)
          if (parsed === null) return yield* unavailable("the Space's spacesd gave an answer the teleport didn't understand")
          if (isLast) {
            last = parsed.result
            break
          }
          offset = end
        }
        const sent = [...wanted]
        const record: TeleportImport = {
          import_id: importId,
          space_id: space.id,
          app: b.app,
          label: sent.length <= 3 ? sent.join(", ") : `${sent.slice(0, 2).join(", ")} and ${sent.length - 2} more`,
          site_count: sent.length,
          expires_at: expiresMs === 0 ? null : Timestamp.make(DateTime.formatIso(DateTime.makeUnsafe(expiresMs))),
          created_at: yield* nowTimestamp,
        }
        yield* repo.add(record)
        return { import: record, imported: last?.imported ?? [], skipped: [...notes, ...(last?.skipped ?? [])] } satisfies BringResult
      }),
      imports: (spaceId: string) => repo.forSpace(spaceId),
      remove: Effect.fn("Teleport.remove")(function* (importId: string) {
        const record = yield* repo.get(importId)
        if (record === null) return yield* new NotFound({ what: "teleport", id: importId })
        const ep = yield* spaces.endpoint(record.space_id).pipe(
          Effect.asSome,
          Effect.catchTag("NotFound", () => Effect.succeedNone),
        )
        if (Option.isSome(ep)) {
          const ans = yield* grpc(ep.value.port, ep.value.token, wire.WIPE_IMPORT, wire.wipeRequest(importId))
          if ("refused" in ans && !ans.refused.startsWith(`${wire.NOT_FOUND}:`) && ans.refused !== wire.NOT_FOUND)
            return yield* unavailable(`the Space's spacesd couldn't remove the sign-ins (${ans.refused})`)
          if ("message" in ans) wire.parseWipe(ans.message)
        }
        return yield* repo.remove(importId)
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
