// HE-148 / HE-153 / HE-167: the `images` MCP server (apps/server/src/images), which generates and edits images with
// Antigravity or GPT Image (via Codex). The thread shows a generated or edited image in place of its call: the
// attachment the call's answer names.

/** The server's name, as runs are given it and as a project turns it off by. */
export const IMAGES_SERVER = "images"
export const GENERATE_IMAGE_TOOL = "generate_image"
export const EDIT_IMAGE_TOOL = "edit_image"

const KEPT = /attachments[/\\]([0-9A-Fa-f]{32})[/\\]([A-Za-z0-9._-]+\.(?:png|jpg|webp|gif))/

/** The attachment a `generate_image` or `edit_image` call's answer says it kept the image as. */
export const generatedImage = (answer: string): { readonly id: string; readonly name: string } | null => {
  const m = KEPT.exec(answer)
  return m === null || m[1] === undefined || m[2] === undefined ? null : { id: m[1], name: m[2] }
}
