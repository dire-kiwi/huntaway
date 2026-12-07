// HE-148: an image the agent generated, in place of its `generate_image` call; the call as a tool row while it runs or if
// it failed.
import { generatedImage } from "@huntaway/shared"
import { GeneratedImage } from "../../images/GeneratedImage"
import { fieldsOf, stringOf } from "./fields"
import type { Call } from "./threadModel"
import { ToolGroup } from "./tools"

export function GeneratedImageRow({ call, running, hostId, cwd }: { call: Call; running: boolean; hostId: string; cwd?: string | null | undefined }) {
  const file = call.result && !call.result.isError ? generatedImage(call.result.content) : null
  if (file === null) return <ToolGroup calls={[call]} running={running} cwd={cwd} />
  const input = fieldsOf(call.input)
  const title = stringOf(input.title) ?? "Generated image"
  // Its height is the same before the image is read, so the thread doesn't move under its reader.
  return (
    <figure data-generated-image className="w-fit max-w-full">
      <GeneratedImage
        hostId={hostId}
        file={file}
        title={title}
        prompt={stringOf(input.prompt)}
        fit="natural"
        className="h-80 min-w-40 max-w-full narrow:h-52"
      />
      <figcaption className="mt-1 text-[12px] text-muted">{title}</figcaption>
    </figure>
  )
}
