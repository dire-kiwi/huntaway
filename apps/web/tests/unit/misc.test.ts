import { assert, describe, expect, it } from "@effect/vitest"
import type { HostProject } from "@huntaway/client"
import { HostId, ProfileId, ProjectId, Timestamp, type Turn } from "@huntaway/contracts"
import { isRewindCommand, rewindChoices } from "../../src/components/task/rewindCommand"
import { onTaskHost } from "../../src/components/task/thread/forwardPort"
import { SIGN_INS_TOOL, signInsAnswer, signInsAsk } from "../../src/components/task/thread/signIns"
import { profileGroupNames } from "../../src/projectGroups"
import { floatToPcm16, insertDictation } from "../../src/speech/recorder"
import { rpcUrl } from "../../src/state/auth"
import { project as wireProject } from "../../../../packages/client/test/fixtures"

const project = (id: string, profile_id: string, group_name: string | null, host_id = "h1"): HostProject =>
  Object.assign(wireProject({ id: ProjectId.make(id), profile_id: ProfileId.make(profile_id), group_name }), { host_id: HostId.make(host_id) })

const turn = (n: number, message_id: number | null, fields: Partial<Turn> = {}): Turn => ({
  turn: n,
  n,
  before_n: n - 1,
  run_id: null,
  message_id,
  text: `message ${message_id}`,
  auto: false,
  review_round: null,
  status: "done",
  stale: false,
  at: Timestamp.make("2026-11-24T00:00:00.000Z"),
  head: null,
  before_head: null,
  stats: null,
  diff: false,
  rewind: { ok: true, conversation: { ok: true, fresh: false } },
  ...fields,
})

describe("dictation", () => {
  it("writes samples as 16-bit little-endian PCM, clipped to the range", () => {
    const view = new DataView(floatToPcm16(new Float32Array([0, -1, 1, 0.5, 2, -2])).buffer)
    assert.deepStrictEqual(
      [0, 1, 2, 3, 4, 5].map((i) => view.getInt16(i * 2, true)),
      [0, -32768, 32767, 16384, 32767, -32768],
    )
  })

  it("puts what was heard at the selection, with a space between it and the words either side", () => {
    assert.deepStrictEqual(insertDictation("", 0, 0, " Hello there. "), { text: "Hello there.", caret: 12 })
    assert.deepStrictEqual(insertDictation("Fix it", 6, 6, "and test it"), { text: "Fix it and test it", caret: 18 })
    assert.deepStrictEqual(insertDictation("Fix  please", 4, 4, "the bug"), { text: "Fix the bug please", caret: 11 })
    assert.deepStrictEqual(insertDictation("Fix the bug.", 4, 11, "it"), { text: "Fix it.", caret: 6 })
    assert.deepStrictEqual(insertDictation("Fixit", 3, 3, "x"), { text: "Fix x it", caret: 5 })
    assert.deepStrictEqual(insertDictation("Fix it", 2, 4, "  "), { text: "Fix it", caret: 4 })
  })
})

describe("onTaskHost", () => {
  it("is the desktop app on its own server's machine, for that server's task", () => assert.isTrue(onTaskHost("h1", "h1", true)))
  it("is not a linked host's task, even in the app on its own server's machine", () => assert.isFalse(onTaskHost("h2", "h1", true)))
  it("is not the app with a serverUrl (a remote server, or a tunnel at localhost), nor a browser", () => assert.isFalse(onTaskHost("h1", "h1", false)))
  it("is not before the board says its host", () => assert.isFalse(onTaskHost("h1", null, true)))
})

describe("the groups a project can be put in", () => {
  it("are its own profile's on its own host", () => {
    const projects = [
      project("a", "work", "Clients"),
      project("b", "personal", "Hobbies"),
      project("c", "work", "Internal"),
      project("d", "work", null),
      project("e", "work", "Elsewhere", "h2"),
    ]
    assert.deepStrictEqual(profileGroupNames(projects, project("d", "work", null)), ["Clients", "Internal"])
    assert.deepStrictEqual(profileGroupNames(projects, project("x", "personal", null)), ["Hobbies"])
  })
})

describe("rewindCommand", () => {
  it("knows /rewind on its own, and nothing else", () => {
    expect(["/rewind", "  /rewind \n", "/rewind me", "/rewinds", "rewind"].map(isRewindCommand)).toStrictEqual([true, true, false, false, false])
  })

  it("offers each message's first turn, newest first, without the turns rewound past or the agent's own", () => {
    const turns = [turn(1, 10), turn(2, null), turn(3, 12), turn(4, 12), turn(5, 14, { stale: true }), turn(6, 15)]
    expect(rewindChoices(turns).map((t) => t.turn)).toStrictEqual([6, 3, 1])
    expect(rewindChoices([])).toStrictEqual([])
  })
})

describe("the sign-ins card", () => {
  const input = {
    space: "s1",
    space_name: "Signed",
    browser: "chromium",
    browser_label: "Chromium",
    profile: "Default",
    profile_label: "Me",
    sites: ["github.com", "stray.com"],
    offered: [
      { site: "github.com", cookie_count: 9, storage_count: 2, identity_provider: false },
      { site: "google.com", cookie_count: 4, storage_count: 0, identity_provider: true },
    ],
    not_found: ["nothere.com"],
  }

  it("reads the prompt's Space, profile and offered sites; only offered sites start ticked", () => {
    expect(signInsAsk(SIGN_INS_TOOL, input)).toEqual({
      space: "Signed",
      browser: "Chromium",
      profile: "Me",
      offered: [
        { site: "github.com", cookies: 9, storage: 2, identity: false },
        { site: "google.com", cookies: 4, storage: 0, identity: true },
      ],
      ticked: ["github.com"],
      notFound: ["nothere.com"],
    })
    expect(signInsAsk("mcp__spaces__space_bash", input)).toBeNull()
  })

  it("answers with the input as asked and the sites left ticked", () => {
    expect(signInsAnswer(input, ["google.com"])).toEqual({ ...input, sites: ["google.com"] })
  })
})

describe("the server's address", () => {
  it("is the page's own host's /api/rpc, over wss for an https page", () => {
    expect(rpcUrl({ protocol: "http:", host: "127.0.0.1:5173" })).toBe("ws://127.0.0.1:5173/api/rpc")
    expect(rpcUrl({ protocol: "https:", host: "board.example.com" })).toBe("wss://board.example.com/api/rpc")
  })
})
