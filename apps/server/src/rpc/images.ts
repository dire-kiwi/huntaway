import { Effect } from "effect"
import { ImageRpcs, NotFound } from "@huntaway/contracts"
import { Images } from "../images/Images.ts"

const notFound = (e: { readonly id: string }) => Effect.fail(new NotFound({ what: "image", id: e.id }))

export const ImageHandlers = ImageRpcs.toLayer(
  Effect.gen(function* () {
    const images = yield* Images
    return ImageRpcs.of({
      "images.list": ({ project_id }) => images.list(project_id),
      "images.ofTask": ({ task_id }) => images.ofTask(task_id),
      "images.attach": ({ id, attached }) => images.attach(id, attached).pipe(Effect.catchTag("ImageNotFound", notFound)),
      "images.remove": ({ id }) => images.remove(id).pipe(Effect.catchTag("ImageNotFound", notFound)),
    })
  }),
)
