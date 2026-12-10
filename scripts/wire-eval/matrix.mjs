// Offline optimization & encoding evaluation matrix on exact captured server payloads (HE-159).
import zlib from "node:zlib"
import { mulberry32 } from "./seed.mjs"

export const round = (x, d = 1) => Math.round(x * 10 ** d) / 10 ** d

function compactTask(t) {
  const out = {}
  for (const [k, v] of Object.entries(t)) {
    if (v === null || v === false || v === "" || (Array.isArray(v) && v.length === 0)) continue
    out[k] = v
  }
  return out
}

function diffTask(prev, next) {
  const patch = {}
  for (const k of Object.keys(next)) {
    if (JSON.stringify(prev[k]) !== JSON.stringify(next[k])) patch[k] = next[k]
  }
  return patch
}

function deflateStreamBytes(frames, options = {}) {
  const start = performance.now()
  const deflater = zlib.createDeflateRaw(options)
  const chunks = []
  let totalWire = 0
  deflater.on("data", (c) => chunks.push(c))
  return new Promise((resolvePromise, rejectPromise) => {
    deflater.on("error", rejectPromise)
    let i = 0
    const next = () => {
      if (i >= frames.length) {
        deflater.end()
        const elapsedMs = performance.now() - start
        resolvePromise({ wireBytes: totalWire, cpuMs: elapsedMs })
        return
      }
      deflater.write(frames[i++])
      deflater.flush(zlib.constants.Z_SYNC_FLUSH, () => {
        for (const c of chunks) totalWire += c.byteLength
        chunks.length = 0
        next()
      })
    }
    next()
  })
}

function deflatePerFrameBytes(frames, options = {}) {
  const start = performance.now()
  let wireBytes = 0
  for (const frame of frames) wireBytes += zlib.deflateRawSync(frame, options).byteLength
  return { wireBytes, cpuMs: performance.now() - start }
}

export async function runOfflineMatrix({ snapshot, liveEvents, threadSnapshot }) {
  const results = {}

  // 1. Board Snapshot comparison
  const snapRaw = Buffer.from(`${JSON.stringify(snapshot)}\n`)
  const snapDeflateDefault = await deflateStreamBytes([snapRaw], { level: 6 })
  const snapDeflateL1 = await deflateStreamBytes([snapRaw], { level: 1 })
  const snapDeflateL9 = await deflateStreamBytes([snapRaw], { level: 9 })

  const tBrStart = performance.now()
  const snapBr4 = zlib.brotliCompressSync(snapRaw, { params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 4 } })
  const snapBr4Ms = performance.now() - tBrStart

  const tZstdStart = performance.now()
  const snapZstd = zlib.zstdCompressSync(snapRaw)
  const snapZstdMs = performance.now() - tZstdStart

  // Compact tasks (omit null/false/""/[])
  const compactSnap = { ...snapshot, tasks: snapshot.tasks.map(compactTask) }
  const compactRaw = Buffer.from(`${JSON.stringify(compactSnap)}\n`)
  const compactDeflate = await deflateStreamBytes([compactRaw], { level: 6 })

  // Pruned snapshot: exclude archived projects' tasks
  const archivedProjIds = new Set(snapshot.archived_projects.map((p) => p.id))
  const noArchProjTasks = snapshot.tasks.filter((t) => !(t.project_id && archivedProjIds.has(t.project_id)))
  const noArchProjRaw = Buffer.from(`${JSON.stringify({ ...snapshot, tasks: noArchProjTasks })}\n`)
  const noArchProjDeflate = await deflateStreamBytes([noArchProjRaw], { level: 6 })

  // Pruned snapshot: also exclude non-running kind='review' threads
  const noIdleReviewsTasks = noArchProjTasks.filter((t) => !(t.kind === "review" && !t.running))
  const noIdleReviewsRaw = Buffer.from(`${JSON.stringify({ ...snapshot, tasks: noIdleReviewsTasks })}\n`)
  const noIdleReviewsDeflate = await deflateStreamBytes([noIdleReviewsRaw], { level: 6 })

  // Pruned snapshot: also trim review + summaries on status='done' tasks (hydrated lazily via tasks.get on open)
  const slimDoneTasks = []
  for (const t of noIdleReviewsTasks) {
    slimDoneTasks.push(t.status === "done" ? { ...t, review: null, summaries: [] } : t)
  }
  const slimDoneRaw = Buffer.from(`${JSON.stringify({ ...snapshot, tasks: slimDoneTasks })}\n`)
  const slimDoneDeflate = await deflateStreamBytes([slimDoneRaw], { level: 6 })

  // Combined: pruned + slim done + compact default-omission
  const combinedTasks = slimDoneTasks.map(compactTask)
  const combinedRaw = Buffer.from(`${JSON.stringify({ ...snapshot, tasks: combinedTasks })}\n`)
  const combinedDeflate = await deflateStreamBytes([combinedRaw], { level: 6 })

  results.board_snapshot = {
    ndjson_uncompressed: { rawBytes: snapRaw.byteLength, wireBytes: snapRaw.byteLength },
    ndjson_deflate_l6_current: { rawBytes: snapRaw.byteLength, wireBytes: snapDeflateDefault.wireBytes, cpuMs: round(snapDeflateDefault.cpuMs) },
    ndjson_deflate_l1: { rawBytes: snapRaw.byteLength, wireBytes: snapDeflateL1.wireBytes, cpuMs: round(snapDeflateL1.cpuMs) },
    ndjson_deflate_l9: { rawBytes: snapRaw.byteLength, wireBytes: snapDeflateL9.wireBytes, cpuMs: round(snapDeflateL9.cpuMs) },
    ndjson_brotli_q4: { rawBytes: snapRaw.byteLength, wireBytes: snapBr4.byteLength, cpuMs: round(snapBr4Ms) },
    ndjson_zstd: { rawBytes: snapRaw.byteLength, wireBytes: snapZstd.byteLength, cpuMs: round(snapZstdMs) },
    compact_keys_only: { rawBytes: compactRaw.byteLength, wireBytes: compactDeflate.wireBytes, cpuMs: round(compactDeflate.cpuMs) },
    prune_archived_projects: { rawBytes: noArchProjRaw.byteLength, wireBytes: noArchProjDeflate.wireBytes, cpuMs: round(noArchProjDeflate.cpuMs) },
    prune_arch_and_idle_reviews: { rawBytes: noIdleReviewsRaw.byteLength, wireBytes: noIdleReviewsDeflate.wireBytes, cpuMs: round(noIdleReviewsDeflate.cpuMs) },
    prune_and_slim_done: { rawBytes: slimDoneRaw.byteLength, wireBytes: slimDoneDeflate.wireBytes, cpuMs: round(slimDoneDeflate.cpuMs) },
    combined_prune_slim_compact: { rawBytes: combinedRaw.byteLength, wireBytes: combinedDeflate.wireBytes, cpuMs: round(combinedDeflate.cpuMs) },
  }

  // 2. Live Board Task Events: full task vs delta patch
  const fullEventFrames = liveEvents.map((e) => Buffer.from(`${JSON.stringify({ _tag: "Chunk", requestId: "1", values: [e.afterEvent] })}\n`))
  const patchEventFrames = liveEvents.map((e) =>
    Buffer.from(
      `${JSON.stringify({ _tag: "Chunk", requestId: "1", values: [{ type: "task_patch", id: e.id, patch: diffTask(e.before, e.after), seq: e.afterEvent.seq }] })}\n`,
    ),
  )
  const fullRawBytes = fullEventFrames.reduce((a, b) => a + b.byteLength, 0)
  const patchRawBytes = patchEventFrames.reduce((a, b) => a + b.byteLength, 0)
  const fullDeflateCtx = await deflateStreamBytes(fullEventFrames, { level: 6 })
  const patchDeflateCtx = await deflateStreamBytes(patchEventFrames, { level: 6 })
  const fullDeflateNoCtx = deflatePerFrameBytes(fullEventFrames, { level: 6 })
  const patchDeflateNoCtx = deflatePerFrameBytes(patchEventFrames, { level: 6 })

  results.live_task_events = {
    full_task_uncompressed: { rawBytes: fullRawBytes, wireBytes: fullRawBytes, frames: fullEventFrames.length },
    full_task_deflate_no_ctx: { rawBytes: fullRawBytes, wireBytes: fullDeflateNoCtx.wireBytes, frames: fullEventFrames.length },
    full_task_deflate_ctx: { rawBytes: fullRawBytes, wireBytes: fullDeflateCtx.wireBytes, frames: fullEventFrames.length },
    delta_patch_uncompressed: { rawBytes: patchRawBytes, wireBytes: patchRawBytes, frames: patchEventFrames.length },
    delta_patch_deflate_no_ctx: { rawBytes: patchRawBytes, wireBytes: patchDeflateNoCtx.wireBytes, frames: patchEventFrames.length },
    delta_patch_deflate_ctx: { rawBytes: patchRawBytes, wireBytes: patchDeflateCtx.wireBytes, frames: patchEventFrames.length },
  }

  // 3. Thread Snapshot window size comparison
  const t300Raw = Buffer.from(`${JSON.stringify(threadSnapshot)}\n`)
  const t300Deflate = await deflateStreamBytes([t300Raw], { level: 6 })
  const last100 = { ...threadSnapshot, items: threadSnapshot.items.slice(-100) }
  const t100Raw = Buffer.from(`${JSON.stringify(last100)}\n`)
  const t100Deflate = await deflateStreamBytes([t100Raw], { level: 6 })
  const last60 = { ...threadSnapshot, items: threadSnapshot.items.slice(-60) }
  const t60Raw = Buffer.from(`${JSON.stringify(last60)}\n`)
  const t60Deflate = await deflateStreamBytes([t60Raw], { level: 6 })

  results.thread_snapshot = {
    window_300_uncompressed: { rawBytes: t300Raw.byteLength, wireBytes: t300Raw.byteLength, items: threadSnapshot.items.length },
    window_300_deflate: { rawBytes: t300Raw.byteLength, wireBytes: t300Deflate.wireBytes, items: threadSnapshot.items.length },
    window_100_deflate: { rawBytes: t100Raw.byteLength, wireBytes: t100Deflate.wireBytes, items: last100.items.length },
    window_60_deflate: { rawBytes: t60Raw.byteLength, wireBytes: t60Deflate.wireBytes, items: last60.items.length },
  }

  // 4. Preview streaming: 300 single-token frames vs 50ms coalesced (10 tokens/frame)
  const sampleWords =
    "The wire protocol evaluation harness measures TCP-level bytes, framing overhead, compression ratios, and CPU time across live Huntaway scenarios. ".split(
      " ",
    )
  const tokenFrames = []
  let offset = 0
  for (let i = 0; i < 300; i++) {
    const tok = `${sampleWords[i % sampleWords.length]} `
    tokenFrames.push(
      Buffer.from(
        `${JSON.stringify({ _tag: "Chunk", requestId: "2", values: [{ type: "preview", thread_id: "task-00001", seq: 400, item_id: "stream:b:1", offset, text: tok }] })}\n`,
      ),
    )
    offset += tok.length
  }
  const coalescedFrames = []
  offset = 0
  for (let i = 0; i < 300; i += 10) {
    let chunk = ""
    for (let j = i; j < Math.min(i + 10, 300); j++) chunk += `${sampleWords[j % sampleWords.length]} `
    coalescedFrames.push(
      Buffer.from(
        `${JSON.stringify({ _tag: "Chunk", requestId: "2", values: [{ type: "preview", thread_id: "task-00001", seq: 400, item_id: "stream:b:1", offset, text: chunk }] })}\n`,
      ),
    )
    offset += chunk.length
  }
  const tokRaw = tokenFrames.reduce((a, b) => a + b.byteLength, 0)
  const coalRaw = coalescedFrames.reduce((a, b) => a + b.byteLength, 0)
  const tokDeflate = await deflateStreamBytes(tokenFrames, { level: 6 })
  const coalDeflate = await deflateStreamBytes(coalescedFrames, { level: 6 })
  const wsHeader = 6
  results.thread_preview_stream = {
    per_token_uncompressed: { rawBytes: tokRaw, wireBytes: tokRaw + tokenFrames.length * wsHeader, frames: tokenFrames.length },
    per_token_deflate: { rawBytes: tokRaw, wireBytes: tokDeflate.wireBytes + tokenFrames.length * wsHeader, frames: tokenFrames.length },
    coalesced_10x_uncompressed: { rawBytes: coalRaw, wireBytes: coalRaw + coalescedFrames.length * wsHeader, frames: coalescedFrames.length },
    coalesced_10x_deflate: { rawBytes: coalRaw, wireBytes: coalDeflate.wireBytes + coalescedFrames.length * wsHeader, frames: coalescedFrames.length },
  }

  // 5. Desktop frame polling: 10 polls of unchanged 150 KiB incompressible PNG (PRNG entropy) vs ETag/hash check
  const fakePng = Buffer.alloc(150 * 1024)
  const pngRng = mulberry32(99173)
  for (let i = 0; i < fakePng.length; i++) fakePng[i] = Math.floor(pngRng() * 256)
  const b64Frame = fakePng.toString("base64")
  const fullDesktopMsg = Buffer.from(
    `${JSON.stringify({ _tag: "Exit", requestId: "3", exit: { _tag: "Success", value: { frame: { mime: "image/png", data: b64Frame, width: 1280, height: 800, pid: 100, window_id: 1, at: "2026-12-10T11:00:00.000Z", hash: "abc123" } } } })}\n`,
  )
  const unchangedMsg = Buffer.from(`${JSON.stringify({ _tag: "Exit", requestId: "3", exit: { _tag: "Success", value: { frame: null, unchanged: true } } })}\n`)
  const desktopFullDeflate = await deflateStreamBytes(
    Array.from({ length: 10 }, () => fullDesktopMsg),
    { level: 6 },
  )
  const desktopDedupDeflate = await deflateStreamBytes([fullDesktopMsg, ...Array.from({ length: 9 }, () => unchangedMsg)], { level: 6 })
  results.desktop_frame_10_polls = {
    full_uncompressed: { rawBytes: fullDesktopMsg.byteLength * 10, wireBytes: fullDesktopMsg.byteLength * 10, polls: 10 },
    full_deflate: { rawBytes: fullDesktopMsg.byteLength * 10, wireBytes: desktopFullDeflate.wireBytes, polls: 10 },
    etag_dedup_deflate: { rawBytes: fullDesktopMsg.byteLength + unchangedMsg.byteLength * 9, wireBytes: desktopDedupDeflate.wireBytes, polls: 10 },
  }

  return results
}
