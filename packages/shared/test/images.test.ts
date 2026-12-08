import { assert, describe, it } from "vite-plus/test"
import { generatedImage } from "../src/images.ts"

// HE-148: the image a `generate_image` call's answer names.

const ID = "0123456789abcdef0123456789abcdef"

describe("generatedImage", () => {
  it("finds the attachment the answer says it was kept as, past the agent's own copy", () => {
    const answer = `[image]\nImage ${ID} is in the gallery.\nA copy you can use: /tmp/t/images/01234567-barn.jpg\n(Kept as /data/attachments/${ID}/barn.jpg.)`
    assert.deepStrictEqual(generatedImage(answer), { id: ID, name: "barn.jpg" })
    assert.deepStrictEqual(generatedImage(`C:\\data\\attachments\\${ID}\\barn.png`), { id: ID, name: "barn.png" })
  })

  it("is none for a failure, or a file that isn't an image", () => {
    assert.isNull(generatedImage("Antigravity made no image."))
    assert.isNull(generatedImage(`/data/attachments/${ID}/page.html`))
  })
})
