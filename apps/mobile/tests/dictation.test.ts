import { describe, expect, it } from "@effect/vitest"
import { dictated, errorMessage, fallsBack, hear, languageOf, SILENCE } from "../src/logic/dictation"

describe("dictation", () => {
  it("puts what is heard after what was typed, a stretch at a time", () => {
    const first = hear(hear(SILENCE, "fix the", false), "fix the login", false)
    expect(dictated("", first)).toBe("fix the login")
    const done = hear(first, " Fix the login page. ", true)
    expect(done).toEqual({ said: "Fix the login page.", saying: "" })
    const next = hear(done, "then run", false)
    expect(dictated("", next)).toBe("Fix the login page. then run")
    expect(dictated("Please", next)).toBe("Please Fix the login page. then run")
    expect(dictated("Please\n", hear(next, "Then run the tests.", true))).toBe("Please\nFix the login page. Then run the tests.")
  })

  it("leaves the field as it was while nothing is heard", () => {
    expect(dictated("typed ", SILENCE)).toBe("typed ")
    expect(dictated("typed", hear(SILENCE, "  ", false))).toBe("typed")
    expect(hear(SILENCE, "", true)).toEqual(SILENCE)
  })

  it("tries the phone's service when the phone itself can't listen", () => {
    expect(["language-not-supported", "service-not-allowed", "network", "not-allowed"].map(fallsBack)).toEqual([true, true, false, false])
  })

  it("says why a dictation failed, and nothing when it was only stopped or silent", () => {
    expect([errorMessage("aborted", ""), errorMessage("no-speech", "No speech detected"), errorMessage("speech-timeout", "")]).toEqual([null, null, null])
    expect(errorMessage("not-allowed", "x")).toContain("microphone")
    expect(errorMessage("network", "x")).toContain("couldn't reach")
    expect(errorMessage("client", " Something odd ")).toBe("Something odd")
    expect(errorMessage("unknown", "")).toBe("The phone's speech recognition failed.")
  })

  it("listens for the phone's language", () => {
    expect(["en-NZ", "en_NZ", "zh-Hans-CN", "", undefined, "C.UTF-8"].map(languageOf)).toEqual(["en-NZ", "en-NZ", "zh-Hans-CN", "en-US", "en-US", "en-US"])
  })
})
