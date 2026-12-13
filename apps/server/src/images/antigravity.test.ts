import { assert, describe, it } from "@effect/vitest"
import { editPrompt, imageExtension, imagePrompt, pickImage, readTurn, sessionFolders } from "./antigravity.ts"

const kindOf = (text: string) => imageExtension(Uint8Array.from(text, (c) => c.charCodeAt(0)))

describe("antigravity", () => {
  it("builds prompts, reads turns, validates session folders, picks images, and sniffs image bytes", () => {
    const asked = imagePrompt("a red barn", "16:9")
    assert.isTrue(asked.includes("<image_description>\na red barn\n</image_description>") && asked.includes("Aspect ratio: 16:9."))
    assert.notInclude(imagePrompt("a red barn", null), "Aspect ratio")
    const edited = editPrompt("/tmp/work/source.png", "add a yellow star", "1:1")
    assert.isTrue(
      edited.includes("/tmp/work/source.png") &&
        edited.includes("<image_description>\nadd a yellow star\n</image_description>") &&
        edited.includes("Aspect ratio: 1:1."),
    )
    assert.notInclude(editPrompt("/tmp/work/source.png", "add a yellow star", null), "Aspect ratio")

    const base =
      'starting\n{"method":"thread/started","params":{"thread":{"id":"s-1"}}}\n' +
      '{"method":"item/completed","params":{"item":{"type":"commandExecution","text":"no"}}}\n' +
      '{"method":"item/completed","params":{"item":{"type":"agentMessage","text":"Here it is."}}}\n'
    assert.deepStrictEqual(readTurn(`${base}{"method":"turn/completed","params":{"turn":{"id":"t","status":"completed"}}}`), {
      session: "s-1",
      reply: "Here it is.",
      error: null,
    })
    assert.strictEqual(readTurn(`${base}{"method":"turn/completed","params":{"turn":{"id":"t","status":"failed","error":{"message":"quota"}}}}`).error, "quota")
    assert.deepStrictEqual(readTurn(""), { session: null, reply: "", error: null })

    assert.deepStrictEqual(sessionFolders("s-1", ["/h/.gemini", "/h/.gemini"]), [
      "/h/.gemini/antigravity-cli/brain/s-1",
      "/h/.gemini/antigravity-acp/brain/s-1",
    ])
    for (const s of ["../../x", "", "a/b", ".."]) assert.deepStrictEqual(sessionFolders(s, ["/h"]), [])
    const files = [
      { name: "old.jpg", modified: 1 },
      { name: "mid.jpg", modified: 2 },
      { name: "new.jpg", modified: 3 },
    ]
    assert.deepStrictEqual(
      [pickImage(files, "I tried old.jpg, then [this](file:///x/mid.jpg)")?.name, pickImage(files, "Done.")?.name, pickImage([], "Done.")],
      ["mid.jpg", "new.jpg", null],
    )
    const bytes = ["\x89PNG\r\n\x1a\n", "\xff\xd8\xff\xe0", "GIF89a", "RIFF\0\0\0\0WEBP", "RIFF\0\0\0\0WAVE", "<svg>", ""]
    assert.deepStrictEqual(bytes.map(kindOf), ["png", "jpg", "gif", "webp", null, null, null])
  })
})
