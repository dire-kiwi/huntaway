import { assert, describe, it } from "@effect/vitest"
import { editPrompt, imageExtension, imagePrompt, pickImage, readTurn, sessionFolders } from "./antigravity.ts"

// HE-148: the parts of asking Antigravity for an image that need no Antigravity.

/** What an image whose bytes are `text`'s is. */
const kindOf = (text: string) => imageExtension(Uint8Array.from(text, (c) => c.charCodeAt(0)))

describe("antigravity", () => {
  it("asks for one image, its description set apart, with the aspect ratio if there is one", () => {
    const asked = imagePrompt("a red barn", "16:9")
    assert.include(asked, "<image_description>\na red barn\n</image_description>")
    assert.include(asked, "Aspect ratio: 16:9.")
    assert.notInclude(imagePrompt("a red barn", null), "Aspect ratio")
  })

  it("asks to edit a staged image, with its path, edit description and optional aspect ratio (HE-153)", () => {
    const asked = editPrompt("/tmp/work/source.png", "add a yellow star", "1:1")
    assert.include(asked, "/tmp/work/source.png")
    assert.include(asked, "<image_description>\nadd a yellow star\n</image_description>")
    assert.include(asked, "Aspect ratio: 1:1.")
    assert.notInclude(editPrompt("/tmp/work/source.png", "add a yellow star", null), "Aspect ratio")
  })

  it("reads a turn's session, reply and failure, whatever else is printed", () => {
    const lines = [
      "starting",
      '{"method":"thread/started","params":{"thread":{"id":"s-1"}}}',
      '{"method":"item/completed","params":{"item":{"type":"commandExecution","text":"no"}}}',
      '{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"Here it is."}}}',
    ]
    const done = '{"method":"turn/completed","params":{"turn":{"id":"t","status":"completed"}}}'
    assert.deepStrictEqual(readTurn([...lines, done].join("\n")), { session: "s-1", reply: "Here it is.", error: null })
    const broke = '{"method":"turn/completed","params":{"turn":{"id":"t","status":"failed","error":{"message":"quota"}}}}'
    assert.strictEqual(readTurn([...lines, broke].join("\n")).error, "quota")
    assert.deepStrictEqual(readTurn(""), { session: null, reply: "", error: null })
  })

  it("looks in a session's folders only, whatever the session is called", () => {
    assert.deepStrictEqual(sessionFolders("s-1", ["/h/.gemini", "/h/.gemini"]), [
      "/h/.gemini/antigravity-cli/brain/s-1",
      "/h/.gemini/antigravity-acp/brain/s-1",
    ])
    for (const session of ["../../x", "", "a/b", ".."]) assert.deepStrictEqual(sessionFolders(session, ["/h"]), [])
  })

  it("picks the last image the reply names, else the newest", () => {
    const files = [
      { name: "old.jpg", modified: 1 },
      { name: "mid.jpg", modified: 2 },
      { name: "new.jpg", modified: 3 },
    ]
    assert.strictEqual(pickImage(files, "I tried old.jpg, then [this](file:///x/mid.jpg)")?.name, "mid.jpg")
    assert.strictEqual(pickImage(files, "Done.")?.name, "new.jpg")
    assert.isNull(pickImage([], "Done."))
  })

  it("tells an image by its bytes, not its name", () => {
    assert.deepStrictEqual(["\x89PNG\r\n\x1a\n", "\xff\xd8\xff\xe0", "GIF89a", "RIFF\0\0\0\0WEBP", "RIFF\0\0\0\0WAVE", "<svg>", ""].map(kindOf), [
      "png",
      "jpg",
      "gif",
      "webp",
      null,
      null,
      null,
    ])
  })
})
