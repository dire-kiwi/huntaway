import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { HttpClientRequest } from "effect/http"
import { fakeSocks, hostEcho } from "@huntaway/testing"
import { checkSocksProxy, chromeProxyArgs, isLoopback, proxiedTo, socksClient } from "./socks.ts"

describe("the SOCKS proxy", () => {
  it.effect("validates proxy URLs, excludes loopback hosts, and proxies IPv4/IPv6 requests", () =>
    Effect.gen(function* () {
      const ok: ReadonlyArray<readonly [string, string | null]> = [
        [" socks5://127.0.0.1:1080 ", "socks5://127.0.0.1:1080"],
        ["socks5h://proxy.lan:9050", "socks5://proxy.lan:9050"],
        ["socks://proxy.lan", "socks5://proxy.lan:1080"],
        ["socks5://[::1]:1080/", "socks5://[::1]:1080"],
        ["  ", null],
      ]
      for (const [given, stored] of ok) assert.strictEqual(yield* checkSocksProxy(given), stored, given)
      for (const bad of ["127.0.0.1:1080", "http://proxy:3128", "socks4://proxy:1080", "socks5://me:pw@proxy:1080", "socks5://proxy:1080/x", "socks5://"]) {
        assert.strictEqual((yield* Effect.flip(checkSocksProxy(bad))).field, "socks_proxy", bad)
      }
      for (const h of ["localhost", "app.localhost", "127.0.0.1", "127.1.2.3", "[::1]", "::1"]) assert.isTrue(isLoopback(h), h)
      for (const h of ["preview.example", "10.0.0.5", "localhost.example", "128.0.0.1"]) assert.isFalse(isLoopback(h), h)
      assert.deepStrictEqual(
        [
          proxiedTo("socks5://p:1080", "https://pr-3.preview.example/"),
          proxiedTo("socks5://p:1080", "http://localhost:5173/"),
          proxiedTo(null, "https://pr-3.preview.example/"),
        ],
        [true, false, false],
      )
      assert.deepStrictEqual([chromeProxyArgs(null), chromeProxyArgs("socks5://p:1080")], [[], ["--proxy-server=socks5://p:1080"]])

      const site = yield* hostEcho
      const proxy = yield* fakeSocks(site.port)
      const client = yield* socksClient(proxy.url)
      const res = yield* client.execute(HttpClientRequest.get("http://preview.test:8080/pr/3"))
      assert.deepStrictEqual([res.status, yield* res.text, proxy.asked], [200, "<title>preview.test:8080</title>", ["preview.test:8080"]])
      const moved = yield* client.execute(HttpClientRequest.get("http://preview.test/moved"))
      assert.deepStrictEqual([moved.status, yield* moved.text], [200, "<title>preview.test</title>"])

      const v6 = yield* fakeSocks(site.port, "::1")
      assert.match(v6.url, /^socks5:\/\/\[::1\]:\d+$/u)
      assert.strictEqual(yield* checkSocksProxy(v6.url), v6.url)
      const r6 = yield* (yield* socksClient(v6.url)).execute(HttpClientRequest.get("http://preview.test/"))
      assert.deepStrictEqual([r6.status, v6.asked], [200, ["preview.test:80"]])
    }).pipe(Effect.scoped),
  )
})
