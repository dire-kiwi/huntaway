import { assert, describe, it } from "@effect/vitest"
import { Option, Schema } from "effect"
import { CATALOG, catalogFor, chromiumProfiles, firefoxProfiles, rootsOf } from "./browsers.ts"
import { manifestValue, signInEntries, tar } from "./bundle.ts"
import type { CookieRow } from "./bundle.ts"
import { storageItems, storageOrigins } from "./chromiumStorage.ts"
import type { StorageFile } from "./chromiumStorage.ts"
import { latest, readLog, readTable } from "./leveldb.ts"
import { approvedSites, askInput, checkSites, pickProfile } from "./request.ts"
import type { Candidate } from "./request.ts"
import { isIdentityProvider, isPublicSuffix, looksSignedIn, normalizeHost, originHost, siteOf } from "./sites.ts"
import { unsnappy } from "./snappy.ts"
import { headerRefusal, importRequest, manifestRequest, parseImport, parseManifest, parseWipe, unframe, wipeRequest } from "./wire.ts"

const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const enc = (s: string) => new TextEncoder().encode(s)
const dec = new TextDecoder()
const jsonBytes = (v: unknown) => enc(Option.getOrElse(Schema.encodeOption(Schema.fromJsonString(Schema.Unknown))(v), () => "null"))
const site = (s: string, cookie_count: number, identity_provider = false) => ({ site: s, cookie_count, storage_count: 0, signed_in: true, identity_provider })
const putRecord = (key: string, value: string): Array<number> => {
  const [k, v] = [enc(key), enc(value)]
  return [1, k.length, ...k, v.length, ...v]
}
const logFile = (records: ReadonlyArray<ReadonlyArray<number>>): Uint8Array => {
  const batch = [0, 0, 0, 0, 0, 0, 0, 0, records.length, 0, 0, 0, ...records.flat()]
  return Uint8Array.from([0, 0, 0, 0, batch.length & 0xff, (batch.length >> 8) & 0xff, 1, ...batch])
}
const frame = (m: Uint8Array) => Uint8Array.from([0, (m.length >>> 24) & 0xff, (m.length >>> 16) & 0xff, (m.length >>> 8) & 0xff, m.length & 0xff, ...m])

const fieldBytes = (b: Uint8Array): Map<number, Array<Uint8Array | number>> => {
  const out = new Map<number, Array<Uint8Array | number>>()
  let i = 0
  const varint = () => {
    let [v, s] = [0, 1]
    for (;;) {
      const x = b[i++] ?? 0
      v += (x & 0x7f) * s
      if (x < 0x80) return v
      s *= 0x80
    }
  }
  const add = (n: number, v: Uint8Array | number) => out.set(n, [...(out.get(n) ?? []), v])
  while (i < b.length) {
    const k = varint()
    const no = Math.floor(k / 8)
    if (k % 8 === 0) add(no, varint())
    else if (k % 8 === 2) {
      const len = varint()
      add(no, b.subarray(i, i + len))
      i += len
    } else break
  }
  return out
}
const bytesAt = (m: Map<number, Array<Uint8Array | number>>, no: number): Uint8Array => {
  const v = m.get(no)?.[0]
  return v instanceof Uint8Array ? v : new Uint8Array()
}
const intAt = (m: Map<number, Array<Uint8Array | number>>, no: number): number => {
  const v = m.get(no)?.[0]
  return typeof v === "number" ? v : -1
}

const block = (entries: ReadonlyArray<readonly [ReadonlyArray<number>, ReadonlyArray<number>]>): Array<number> =>
  entries.flatMap(([k, v]) => [0, k.length, v.length, ...k, ...v]).concat(0, 0, 0, 0, 1, 0, 0, 0)
const internal = (user: string, type: number) => [...enc(user), type, 7, 0, 0, 0, 0, 0, 0]
const le32 = (n: number) => [n & 0xff, (n >>> 8) & 0xff, (n >>> 16) & 0xff, (n >>> 24) & 0xff]
const table = (user: string, value: string, indexType: number): Uint8Array => {
  const [data, meta, trailer] = [block([[internal(user, 1), [...enc(value)]]]), block([]), [0, 0, 0, 0, 0]]
  const index = block([[internal(user, indexType), [0, data.length]]])
  const indexAt = data.length + 5
  const handles = [indexAt + index.length + 5, meta.length, indexAt, index.length]
  const footer = [...handles, ...Array.from({ length: 40 - handles.length }, () => 0), ...le32(0x8b80fb57), ...le32(0xdb477524)]
  return Uint8Array.from([...data, ...trailer, ...index, ...trailer, ...meta, ...trailer, ...footer])
}

describe("teleport wire, bundle, snappy, leveldb, and localStorage", () => {
  it("encodes/decodes gRPC-Web wire messages and frames", () => {
    const mf = fieldBytes(manifestRequest("chrome").subarray(5))
    eq([dec.decode(bytesAt(mf, 1)), intAt(mf, 2)], ["chrome", 1])

    const data = Uint8Array.from([1, 2, 3, 4])
    const mid = fieldBytes(importRequest({ importId: "imp", app: "chrome", offset: 0, data, commit: null }).subarray(5))
    eq([dec.decode(bytesAt(mid, 1)), [...bytesAt(mid, 5)], mid.get(6)], ["imp", [1, 2, 3, 4], undefined])
    const last = fieldBytes(importRequest({ importId: "imp", app: "chrome", offset: 4, data, commit: { sha256: "ab", expiresAtMs: 0 } }).subarray(5))
    eq([intAt(last, 6), dec.decode(bytesAt(last, 7))], [1, "ab"])
    assert.strictEqual(dec.decode(bytesAt(fieldBytes(wipeRequest("imp-1").subarray(5)), 1)), "imp-1")

    const m = parseManifest(Uint8Array.from([8, 1, 40, 1, 58, 6, 99, 104, 114, 111, 109, 101, 58, 7, 102, 105, 114, 101, 102, 111, 120]))
    assert.isNotNull(m)
    eq([m?.supported, m?.bundleVersion, m?.supportedApps], [true, 1, ["chrome", "firefox"]])
    const res = Uint8Array.from([10, 7, 99, 111, 111, 107, 105, 101, 115])
    const a = parseImport(Uint8Array.from([8, 10, 26, res.length, ...res]))
    eq([a?.receivedBytes, a?.result?.imported], [10, ["cookies"]])

    assert.isTrue("message" in unframe(frame(Uint8Array.from([8, 1]))))
    const trailer = enc("grpc-status: 5\r\ngrpc-message: not%20found\r\n")
    eq(unframe(Uint8Array.from([0x80, 0, 0, 0, trailer.length, ...trailer])), { refused: "5: not found" })
    eq([headerRefusal({ "grpc-status": "0" }), headerRefusal({ "grpc-status": "7", "grpc-message": "denied" })], [null, "7: denied"])
    const w = parseWipe(Uint8Array.from([10, 3, 105, 109, 112, 32, 3]))
    eq([w?.wiped, w?.cookieRowsRemoved], [["imp"], 3])
  })

  it("builds tar bundles, decompresses snappy, and reads leveldb/localStorage", () => {
    const cookie: CookieRow = {
      host_key: ".github.com",
      name: "sess",
      value: Uint8Array.from([1, 2, 3]),
      path: "/",
      expires_utc: 0,
      is_secure: true,
      is_httponly: true,
      samesite: 1,
    }
    const parts = signInEntries("chrome", [cookie], [{ origin: "https://github.com", key: "k", value: "v" }]).map((e) => ({
      path: e.path,
      mode: e.mode,
      bytes: jsonBytes(e.value),
    }))
    const manifest = {
      path: "manifest.json",
      mode: 0o644,
      bytes: jsonBytes(
        manifestValue(
          "chrome",
          parts,
          parts.map(() => "x"),
        ),
      ),
    }
    const archive = tar([manifest, ...parts])
    eq([dec.decode(archive.subarray(0, 100)).replace(/\0.*$/u, ""), archive.length % 512], ["manifest.json", 0])
    assert.isTrue(archive.subarray(archive.length - 1024).every((b) => b === 0))
    const joined = dec.decode(archive)
    assert.isTrue(joined.includes("cookies.json") && joined.includes("AQID"))
    eq([signInEntries("chrome", [], [])[0]?.path, signInEntries("firefox", [], [])[0]?.path], ["tabs.json", "firefox/tabs.json"])

    assert.strictEqual(dec.decode(unsnappy(Uint8Array.from([0x06, 0x08, 0x61, 0x62, 0x63, 0x0a, 0x03, 0x00])) ?? new Uint8Array()), "abcabc")
    assert.isNull(unsnappy(Uint8Array.from([0xff, 0xff, 0xff])))
    assert.strictEqual(dec.decode(latest([readLog(logFile([putRecord("a", "one"), putRecord("a", "two")]))]).get("a") ?? new Uint8Array()), "two")
    for (const type of [1, 0])
      assert.strictEqual(dec.decode(latest([readTable(table("k", "v", type))]).get("k") ?? new Uint8Array()), "v", `index key type ${type}`)

    const files: ReadonlyArray<StorageFile> = [
      {
        name: "000003.log",
        bytes: logFile([
          putRecord("META:https://github.com", "\u0000meta"),
          putRecord("_https://github.com\u0000\u0001theme", "\u0001dark"),
          putRecord("_https://other.com\u0000\u0001x", "\u0001y"),
        ]),
      },
    ]
    assert.includeMembers([...storageOrigins(files)], ["https://github.com", "https://other.com"])
    eq([...storageItems(files, new Set(["https://github.com"]))], [{ origin: "https://github.com", key: "theme", value: "dark" }])
  })
})

describe("sites, request sign-ins, and browsers", () => {
  it("groups hosts by public suffix list, detects suffixes/IdPs/cookies, and normalizes hosts", () => {
    const sites =
      "api.github.com=github.com www.example.co.uk=example.co.uk github.com=github.com www.amazon.com.mx=amazon.com.mx bank.com.mx=bank.com.mx " +
      "someone.github.io=someone.github.io 127.0.0.1=127.0.0.1 192.168.0.1=192.168.0.1 localhost=localhost " +
      "mybucket.s3.amazonaws.com=mybucket.s3.amazonaws.com acct.blob.core.windows.net=acct.blob.core.windows.net"
    for (const pair of sites.split(" ")) {
      const [h = "", s = ""] = pair.split("=")
      assert.strictEqual(siteOf(h), s, h)
    }
    const iso =
      ".github.com=github.com=1 api.github.com=github.com=1 evilgithub.com=github.com=0 github.com.evil.example=github.com=0 bank.com.mx=com.mx=0 " +
      "10.0.0.1=0.1=0 127.0.0.1=127.0.0.1=1 10.127.0.0.1=127.0.0.1=0 localhost=localhost=1 app.localhost=localhost=0 sts.amazonaws.com=amazonaws.com=1"
    for (const row of iso.split(" ")) {
      const [h = "", s = "", w = ""] = row.split("=")
      assert.strictEqual(siteOf(h) === s, w === "1", row)
    }
    for (const s of "com com.mx co.kr co.uk github.io".split(" ")) assert.isTrue(isPublicSuffix(s), s)
    for (const s of "github.com amazon.com.mx localhost 127.0.0.1".split(" ")) assert.isFalse(isPublicSuffix(s), s)
    for (const h of "accounts.google.com my-tenant.okta.com google.co.nz google.de google.com.au login.microsoftonline.com live.com".split(" "))
      assert.isTrue(isIdentityProvider(h), h)
    for (const h of ["github.com", "googleblog.example"]) assert.isFalse(isIdentityProvider(h), h)
    eq([looksSignedIn(["__Host-session"]), looksSignedIn(["auth_token"]), looksSignedIn(["theme", "locale"])], [true, true, false])
    eq([normalizeHost(".GitHub.com"), originHost("https://github.com:443"), originHost("not a url")], ["github.com", "github.com", ""])
  })

  it("validates sign-in request sites, picks profiles, filters approvals, and resolves browsers", () => {
    const work: Candidate = {
      browser: "google-chrome",
      browserLabel: "Google Chrome",
      profile: "Profile 1",
      profileLabel: "Work",
      sites: [site("github.com", 3)],
    }
    const me: Candidate = {
      browser: "chromium",
      browserLabel: "Chromium",
      profile: "Default",
      profileLabel: "Me",
      sites: [site("github.com", 9), site("google.com", 4, true), site("figma.com", 1)],
    }
    const raw = [..."GitHub.com com api.github.com github.com co.uk bbc.co.uk com.mx co.kr amazon.com.mx localhost 127.0.0.1".split(" "), " "]
    eq(checkSites(raw), {
      valid: ["github.com", "bbc.co.uk", "amazon.com.mx", "localhost", "127.0.0.1"],
      invalid: ["com", "api.github.com", "co.uk", "com.mx", "co.kr"],
    })
    const wanted = ["github.com", "google.com", "nothere.com"]
    eq([pickProfile([work, me], wanted)?.profile, pickProfile([work], ["nothere.com"])], ["Default", null])
    const input = askInput({ id: "s1", name: "Signed" }, me, wanted)
    eq([input.sites, input.offered.map((o) => o.site), input.not_found], [["github.com"], ["github.com", "google.com"], ["nothere.com"]])
    const offered = ["github.com", "google.com"]
    eq(approvedSites({ sites: ["google.com", "evil.com", "GitHub.com"] }, offered), ["google.com", "github.com"])
    eq([approvedSites({ sites: [] }, offered), approvedSites("garbage", offered)], [[], []])

    const firefox = catalogFor("firefox")
    assert.isNotNull(firefox)
    if (firefox !== null)
      eq(rootsOf(firefox, "/h", "/h/.config").slice(0, 3), ["/h/.config/mozilla/firefox", "/h/.mozilla/firefox", "/h/snap/firefox/common/.mozilla/firefox"])
    const chrome = catalogFor("google-chrome")
    eq(chrome === null ? [] : rootsOf(chrome, "/h", "/x"), ["/x/google-chrome"])

    const keyrings = Object.fromEntries(CATALOG.map((b) => [b.key, b.keyring]))
    eq([keyrings["google-chrome"], keyrings["chromium"], keyrings["firefox"]], ["chrome", "chromium", null])
    const named = CATALOG.filter((b) => b.kind === "chromium").map((b) => b.keyring)
    assert.strictEqual(new Set(named).size, named.length, "no two browsers share a keyring name")

    const ls = dec.decode(jsonBytes({ profile: { info_cache: { "Profile 1": { name: "Work" }, Default: { name: "Me" } } } }))
    eq(chromiumProfiles(ls), [
      { id: "Default", label: "Me" },
      { id: "Profile 1", label: "Work" },
    ])
    eq(chromiumProfiles(null), [{ id: "Default", label: "Default" }])
    const ini = "[Profile0]\nName=default\nIsRelative=1\nPath=abcd.default\n\n[Profile1]\nName=dev\nPath=/abs/dev\n"
    eq(firefoxProfiles(ini), [
      { id: "abcd.default", label: "default" },
      { id: "/abs/dev", label: "dev" },
    ])
  })
})
