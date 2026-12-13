import { assert, describe, it } from "@effect/vitest"
import { Option, Schema } from "effect"
import { AgentConfigId, Timestamp } from "@huntaway/contracts"
import { claudeCredentials, claudeFiles, claudeSettings, codexAuth } from "./agentFiles.ts"
import { imageTag, LABEL, nameProblem, parseInspect, portOf, runArgs, tokenOf, toSpace } from "./containers.ts"
import {
  headerStatus,
  parseViewerTicket,
  POLICY_ALLOW_ACTIVATION,
  requestHeaders,
  responseHeaders,
  SANDBOX,
  sandboxedCsp,
  viewerTicketRequest,
} from "./spacesd.ts"

const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const cspOf = (h: Record<string, string>) => responseHeaders(h, "/p")["content-security-policy"]
const Json = Schema.fromJsonString(Schema.Unknown)
const json = (v: unknown) => Option.getOrThrow(Schema.encodeOption(Json)(v))
const parse = (s: string) => Option.getOrThrow(Schema.decodeOption(Json)(s))
const enc = (s: string) => [...new TextEncoder().encode(s)]
const frame = (f: number, p: ReadonlyArray<number>) => [f, (p.length >>> 24) & 0xff, (p.length >>> 16) & 0xff, (p.length >>> 8) & 0xff, p.length & 0xff, ...p]
const str = (no: number, s: string) => {
  const b = enc(s)
  return [no * 8 + 2, b.length, ...b]
}

describe("spaces plain", () => {
  it("encodes/decodes viewer tickets, refusals, and relay headers", () => {
    const req = viewerTicketRequest({ ttlSeconds: 3600, policy: POLICY_ALLOW_ACTIVATION, clipboard: true, filesRoot: "~" })
    eq([...req], [0, 0, 0, 0, 12, 0x0a, 3, 0x08, 0x90, 0x1c, 0x10, 3, 0x18, 1, 0x22, 1, 0x7e])
    for (const bad of [
      [0, 0xff, 0xff, 0xff, 0xfb],
      [0, 0, 0, 0, 9, 1, 2],
    ])
      assert.strictEqual(parseViewerTicket(Uint8Array.from(bad)), "spacesd's answer didn't parse")
    assert.strictEqual(headerStatus({ "grpc-status": "7", "grpc-message": "100% denied" }), "spacesd refused a viewer ticket (7: 100% denied)")
    assert.strictEqual(headerStatus({ "grpc-status": "7", "grpc-message": "no%20way" }), "spacesd refused a viewer ticket (7: no way)")
    assert.isNull(headerStatus({ "grpc-status": "0" }))

    const body = Uint8Array.from([
      ...frame(0, [...str(1, "v1.abc"), 0x12, 3, 0x08, 0x90, 0x1c, ...str(3, "/viewer/#ticket=v1.abc")]),
      ...frame(0x80, enc("grpc-status:0\r\n")),
    ])
    eq(parseViewerTicket(body), { ticket: "v1.abc", expiresAt: 3600 })
    const ref = Uint8Array.from(frame(0x80, enc("grpc-status:16\r\ngrpc-message:bad%20token\r\n")))
    eq(
      [parseViewerTicket(ref), parseViewerTicket(Uint8Array.from([]))],
      ["spacesd refused a viewer ticket (16: bad token)", "spacesd answered without a viewer ticket"],
    )

    const sb = `frame-ancestors 'self'; ${SANDBOX}`
    const h1 = {
      "content-security-policy": "default-src 'self'; frame-ancestors 'none'; base-uri 'none'",
      location: "/viewer/",
      "content-length": "12",
      "content-encoding": "gzip",
      "x-content-type-options": "nosniff",
    }
    eq(responseHeaders(h1, "/api/spaces/v/t"), {
      "content-security-policy": `default-src 'self'; base-uri 'none', ${sb}`,
      location: "/api/spaces/v/t/viewer/",
      "x-content-type-options": "nosniff",
    })
    const h2 = { "Content-Type": "text/html", "Set-Cookie": "ia.token=x; Path=/", "service-worker-allowed": "/", "clear-site-data": '"storage"' }
    eq(responseHeaders(h2, "/api/spaces/v/t"), { "content-type": "text/html", "content-security-policy": sb })
    assert.strictEqual(cspOf({ "Content-Security-Policy": "sandbox allow-scripts allow-same-origin; script-src *" }), `script-src *, ${sb}`)
    assert.notInclude(SANDBOX, "allow-same-origin")
    assert.strictEqual(sandboxedCsp("script-src * 'unsafe-inline', sandbox allow-scripts allow-same-origin"), `script-src * 'unsafe-inline', ${sb}`)
    assert.strictEqual(
      cspOf({ "content-security-policy": "img-src *", "Content-Security-Policy": "sandbox allow-same-origin allow-scripts; frame-ancestors *" }),
      `img-src *, ${sb}`,
    )
    assert.strictEqual(sandboxedCsp(" , ;SANDBOX allow-same-origin, "), sb)
    const rq = {
      "x-cua-env-authorization": "Bearer v1.x",
      cookie: "a=b",
      host: "board",
      connection: "keep-alive",
      "content-type": "application/grpc-web+proto",
    }
    eq(requestHeaders(rq), { "x-cua-env-authorization": "Bearer v1.x", "content-type": "application/grpc-web+proto" })
  })

  it("prepares agent configs and builds/parses Space containers", () => {
    const claude = claudeCredentials(json({ claudeAiOauth: { accessToken: "at", refreshToken: "rt", expiresAt: 5 } }))
    assert.isTrue(claude !== null && !claude.includes("rt") && claude.includes('"accessToken": "at"'))
    assert.include(codexAuth(json({ tokens: { access_token: "at", refresh_token: "rt" } })) ?? "", '"refresh_token": ""')
    assert.isNull(claudeCredentials("not json"))
    const s = claudeSettings(json({ model: "opus", hooks: { Stop: [] }, statusLine: { command: "x" }, env: { A: "1" } }), [["ANTHROPIC_BASE_URL", "http://p"]])
    eq([parse(s), parse(claudeSettings(null, []))], [{ model: "opus", env: { A: "1", ANTHROPIC_BASE_URL: "http://p" } }, {}])
    eq(
      claudeFiles({ credentials: null, settings: null, memory: "be kind", proxyEnv: [] }).map((f) => f.path),
      [".claude/settings.json", ".claude/CLAUDE.md"],
    )

    const cfgId = AgentConfigId.make("cfg-1")
    const base = {
      id: "abc123",
      name: " Tests ",
      image: "img:1",
      hostId: "h1",
      token: "tok",
      direct: false,
      claude: cfgId,
      codex: null,
      createdAt: "2026-11-15T00:00:00.000Z",
    }
    const args = runArgs(base)
    assert.includeMembers(
      [...args],
      ["--name", "huntaway-space-abc123", "CUA_ENV_TOKEN=tok", "127.0.0.1::3211", `${LABEL.host}=h1`, `${LABEL.name}=Tests`, `${LABEL.claude}=cfg-1`],
    )
    assert.isTrue(args.at(-1) === "img:1" && !args.join(" ").includes(LABEL.codex))
    assert.include([...runArgs({ ...base, name: "x", image: "i", hostId: "h", token: "t", direct: true, claude: null, createdAt: "" })], ":3211")

    const labels = { [LABEL.name]: "Tests", [LABEL.claude]: "cfg-1", [LABEL.direct]: "0", [LABEL.created]: "2026" }
    const inspect = json([
      {
        Name: "/huntaway-space-abc123",
        State: { Status: "running" },
        Config: { Image: "img:1", Env: ["PATH=/bin", "CUA_ENV_TOKEN=tok"], Labels: labels },
        NetworkSettings: { Ports: { "3211/tcp": [{ HostIp: "127.0.0.1", HostPort: "40123" }], "3212/udp": null } },
      },
      { Name: "/something-else", State: { Status: "exited" }, Config: { Image: "x" } },
    ])
    const [c, other] = parseInspect(inspect)
    assert.isDefined(c)
    assert.isDefined(other)
    if (c === undefined || other === undefined) return
    eq([portOf(c), tokenOf(c), toSpace(other, null), parseInspect("nonsense")], [40123, "tok", null, []])
    eq(toSpace(c, "Up 2 minutes"), {
      id: "abc123",
      name: "Tests",
      image: "img:1",
      state: "running",
      detail: "Up 2 minutes",
      direct: false,
      claude_config_id: cfgId,
      codex_config_id: null,
      created_at: Timestamp.make("2026"),
    })
    eq([nameProblem("Browser tests"), nameProblem("  "), nameProblem("a\u0007b")], [null, "a Space needs a name", "no control characters"])
    assert.match(imageTag("ghcr.io/trycua/linux:24.04"), /^huntaway-space:\d+-ghcr\.io_trycua_linux_24\.04$/u)
  })
})
