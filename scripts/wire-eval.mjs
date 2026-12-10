#!/usr/bin/env node
// Evaluation harness for Huntaway data-over-wire optimizations (HE-159).
//
// Starts isolated scratch Huntaway servers (scripts/test-server.sh --no-agents on free 127.0.0.1 ports in $TMPDIR),
// seeds deterministic realistic board + thread data, routes traffic through transparent TCP byte-counting proxies
// (for both direct and hub->host relayed paths), and evaluates:
//   1. Live end-to-end scenarios (actual TCP bytes over the wire, uncompressed payload bytes, frame counts, latency)
//   2. Offline encoding & optimization matrix on the exact payloads captured from the server
//
// Usage:
//   node scripts/wire-eval.mjs                          # full live + offline matrix
//   node scripts/wire-eval.mjs --scale 1000             # board size (default 1000 active-project tasks)
//   node scripts/wire-eval.mjs --save baseline.json     # save metrics for before/after comparison
//   node scripts/wire-eval.mjs --compare baseline.json  # compare current metrics against saved baseline
//   node scripts/wire-eval.mjs --json                   # emit JSON only
import { readFileSync, writeFileSync } from "node:fs"
import { round, runOfflineMatrix } from "./wire-eval/matrix.mjs"
import { seedDatabase } from "./wire-eval/seed.mjs"
import { httpRpcCall, restartTestServer, startTcpProxy, startTestServer, stopTestServer, WsRpcClient } from "./wire-eval/transport.mjs"

// ---- CLI args ----------------------------------------------------------------------------------------------------

const argv = process.argv.slice(2)
const opt = (flag, fallback) => {
  const at = argv.indexOf(flag)
  return at < 0 ? fallback : argv[at + 1]
}
const hasFlag = (name) => argv.includes(name)
const SCALE = Math.max(50, Number(opt("--scale", "1000")) || 1000)
const SAVE_PATH = opt("--save", null)
const COMPARE_PATH = opt("--compare", null)
const JSON_ONLY = hasFlag("--json")
const SKIP_MATRIX = hasFlag("--skip-matrix")
const WINDOW_ITEMS = Number(opt("--window", "300")) || 300

// ---- Helpers -----------------------------------------------------------------------------------------------------

const fmtBytes = (b) => {
  if (b >= 1024 * 1024) return `${(b / (1024 * 1024)).toFixed(2)} MiB`
  if (b >= 1024) return `${(b / 1024).toFixed(1)} KiB`
  return `${b} B`
}

const pct = (now, base) => {
  if (!base) return "n/a"
  const delta = ((now - base) / base) * 100
  return `${delta > 0 ? "+" : ""}${delta.toFixed(1)}%`
}

const waitBoardSnapshot = (client, payload) =>
  new Promise((resolvePromise) => {
    const events = []
    const sub = client.stream("board.watch", payload, (msg) => {
      if (msg.type === "snapshot") resolvePromise({ sub, events, map: new Map(msg.tasks.map((t) => [t.id, t])) })
      else if (msg.type === "task" || msg.type === "task_patch") events.push(msg)
    })
  })

const waitEventCount = async (arr, n) => {
  for (let w = 0; w < 200 && arr.length < n; w++) await new Promise((r) => setTimeout(r, 15))
}

// ---- Live end-to-end evaluation ----------------------------------------------------------------------------------

async function runLiveSuite() {
  const host = startTestServer()
  const hub = startTestServer()
  const hostProxy = await startTcpProxy(host.port)
  const hubProxy = await startTcpProxy(hub.port)
  const linkProxy = await startTcpProxy(host.port)

  try {
    const seed = seedDatabase(host.dataDir, SCALE)
    restartTestServer(host.dataDir)

    const live = {}
    let capturedSnapshot = null
    let capturedThreadSnapshot = null
    const capturedLiveEvents = []

    // Capture a full (legacy) snapshot once for the offline matrix (also verifies legacy client compatibility).
    {
      const legacyClient = new WsRpcClient(`ws://127.0.0.1:${host.port}/api/rpc`, host.token)
      await legacyClient.connect()
      capturedSnapshot = await new Promise((resolvePromise, rejectPromise) => {
        const sub = legacyClient.stream("board.watch", {}, (msg) => {
          if (msg.type === "snapshot") {
            sub.interrupt()
            resolvePromise(msg)
          }
        })
        sub.done.catch(rejectPromise)
      })
      await legacyClient.close()
    }

    // Scenario 1: Direct board.watch initial snapshot (as packages/client subscribes: compact + deltas)
    const boardWatchPayload = { compact: true, deltas: true }
    {
      hostProxy.stats.reset()
      const client = new WsRpcClient(`ws://127.0.0.1:${hostProxy.port}/api/rpc`, host.token)
      const ext = await client.connect()
      const t0 = performance.now()
      const snap = await new Promise((resolvePromise, rejectPromise) => {
        const sub = client.stream("board.watch", boardWatchPayload, (msg) => {
          if (msg.type === "snapshot") {
            sub.interrupt()
            resolvePromise(msg)
          }
        })
        sub.done.catch(rejectPromise)
      })
      const durationMs = performance.now() - t0
      live.board_snapshot_direct = {
        wireBytes: hostProxy.stats.rxBytes + hostProxy.stats.txBytes,
        wireRxBytes: hostProxy.stats.rxBytes,
        wireTxBytes: hostProxy.stats.txBytes,
        payloadBytes: client.rawPayloadRxBytes,
        frames: client.rawFramesRx,
        tasksInSnapshot: snap.tasks.length,
        compressionRatio: round(client.rawPayloadRxBytes / Math.max(1, hostProxy.stats.rxBytes), 2),
        wsExtensions: ext,
        durationMs: round(durationMs),
      }
      await client.close()
    }

    // Scenario 2: Link Hub B -> Host A (through linkProxy) and run relayed board.watch through hubProxy
    const hubRpc = new WsRpcClient(`ws://127.0.0.1:${hub.port}/api/rpc`, hub.token)
    await hubRpc.connect()
    const linked = await hubRpc.call("hub.hosts.add", { url: `http://127.0.0.1:${linkProxy.port}`, token: host.token })
    for (let attempt = 0; attempt < 50; attempt++) {
      const list = await hubRpc.call("hub.hosts.list", null)
      if (list.some((h) => h.id === linked.id && h.connected)) break
      await new Promise((r) => setTimeout(r, 100))
    }

    {
      const { ticket } = await hubRpc.call("hub.hosts.openRelay", { host_id: linked.id, path: "/api/rpc" })
      hubProxy.stats.reset()
      linkProxy.stats.reset()
      const relayed = new WsRpcClient(`ws://127.0.0.1:${hubProxy.port}/api/relay/${ticket}`, null)
      const ext = await relayed.connect()
      const t0 = performance.now()
      const snap = await new Promise((resolvePromise, rejectPromise) => {
        const sub = relayed.stream("board.watch", boardWatchPayload, (msg) => {
          if (msg.type === "snapshot") {
            sub.interrupt()
            resolvePromise(msg)
          }
        })
        sub.done.catch(rejectPromise)
      })
      const durationMs = performance.now() - t0
      live.board_snapshot_relayed_client = {
        wireBytes: hubProxy.stats.rxBytes + hubProxy.stats.txBytes,
        wireRxBytes: hubProxy.stats.rxBytes,
        wireTxBytes: hubProxy.stats.txBytes,
        payloadBytes: relayed.rawPayloadRxBytes,
        frames: relayed.rawFramesRx,
        tasksInSnapshot: snap.tasks.length,
        compressionRatio: round(relayed.rawPayloadRxBytes / Math.max(1, hubProxy.stats.rxBytes), 2),
        wsExtensions: ext,
        durationMs: round(durationMs),
      }
      live.board_snapshot_relayed_link = {
        wireBytes: linkProxy.stats.rxBytes + linkProxy.stats.txBytes,
        wireRxBytes: linkProxy.stats.rxBytes,
        wireTxBytes: linkProxy.stats.txBytes,
        payloadBytes: relayed.rawPayloadRxBytes,
        compressionRatio: round(relayed.rawPayloadRxBytes / Math.max(1, linkProxy.stats.rxBytes), 2),
      }
      await relayed.close()
    }

    // Scenario 3 & 4: Live board updates (40 updates on tasks with descriptions/reviews/summaries), direct + relayed
    {
      const watcherDirect = new WsRpcClient(`ws://127.0.0.1:${hostProxy.port}/api/rpc`, host.token)
      await watcherDirect.connect()
      const { ticket } = await hubRpc.call("hub.hosts.openRelay", { host_id: linked.id, path: "/api/rpc" })
      const watcherRelayed = new WsRpcClient(`ws://127.0.0.1:${hubProxy.port}/api/relay/${ticket}`, null)
      await watcherRelayed.connect()
      const watcherFull = new WsRpcClient(`ws://127.0.0.1:${host.port}/api/rpc`, host.token)
      await watcherFull.connect()
      const writer = new WsRpcClient(`ws://127.0.0.1:${host.port}/api/rpc`, host.token)
      await writer.connect()

      const directSub = await waitBoardSnapshot(watcherDirect, boardWatchPayload)
      const relayedSub = await waitBoardSnapshot(watcherRelayed, boardWatchPayload)
      const fullSub = await waitBoardSnapshot(watcherFull, {})

      hostProxy.stats.reset()
      hubProxy.stats.reset()
      linkProxy.stats.reset()
      watcherDirect.resetCounters()
      watcherRelayed.resetCounters()

      const targetIds = seed.activeTaskIds.slice(0, 10)
      const UPDATES = 40
      const t0 = performance.now()
      for (let i = 0; i < UPDATES; i++) {
        const id = targetIds[i % targetIds.length]
        await writer.call("tasks.update", { id, patch: { starred: i % 2 === 0, position: 1000 + i } })
      }
      await Promise.all([waitEventCount(directSub.events, UPDATES), waitEventCount(relayedSub.events, UPDATES), waitEventCount(fullSub.events, UPDATES)])
      const durationMs = performance.now() - t0

      const latestById = new Map(fullSub.map)
      for (const ev of fullSub.events) {
        if (ev.type === "task") {
          const before = latestById.get(ev.task.id) ?? ev.task
          capturedLiveEvents.push({ id: ev.task.id, before, after: ev.task, afterEvent: ev })
          latestById.set(ev.task.id, ev.task)
        }
      }

      live.board_live_updates_direct = {
        wireBytes: hostProxy.stats.rxBytes + hostProxy.stats.txBytes,
        wireRxBytes: hostProxy.stats.rxBytes,
        payloadBytes: watcherDirect.rawPayloadRxBytes,
        events: directSub.events.length,
        frames: watcherDirect.rawFramesRx,
        durationMs: round(durationMs),
      }
      live.board_live_updates_relayed_client = {
        wireBytes: hubProxy.stats.rxBytes + hubProxy.stats.txBytes,
        wireRxBytes: hubProxy.stats.rxBytes,
        payloadBytes: watcherRelayed.rawPayloadRxBytes,
        events: relayedSub.events.length,
        frames: watcherRelayed.rawFramesRx,
      }
      live.board_live_updates_relayed_link = {
        wireBytes: linkProxy.stats.rxBytes + linkProxy.stats.txBytes,
        wireRxBytes: linkProxy.stats.rxBytes,
      }

      directSub.sub.interrupt()
      relayedSub.sub.interrupt()
      fullSub.sub.interrupt()
      await Promise.all([watcherDirect.close(), watcherRelayed.close(), watcherFull.close(), writer.close()])
    }

    // Scenario 5, 6, 7: Thread open (cold), thread reopen (with since), and thread older page
    {
      hostProxy.stats.reset()
      const client = new WsRpcClient(`ws://127.0.0.1:${hostProxy.port}/api/rpc`, host.token)
      await client.connect()
      const t0 = performance.now()
      const snap = await new Promise((resolvePromise, rejectPromise) => {
        const sub = client.stream("threads.watch", { task_id: seed.threadTaskId, limit: WINDOW_ITEMS }, (msg) => {
          if (msg.type === "snapshot") {
            sub.interrupt()
            resolvePromise(msg)
          }
        })
        sub.done.catch(rejectPromise)
      })
      const durationMs = performance.now() - t0
      capturedThreadSnapshot = snap
      live.thread_open_cold = {
        wireBytes: hostProxy.stats.rxBytes + hostProxy.stats.txBytes,
        wireRxBytes: hostProxy.stats.rxBytes,
        payloadBytes: client.rawPayloadRxBytes,
        items: snap.items.length,
        compressionRatio: round(client.rawPayloadRxBytes / Math.max(1, hostProxy.stats.rxBytes), 2),
        durationMs: round(durationMs),
      }

      hostProxy.stats.reset()
      client.resetCounters()
      const tResume = performance.now()
      const resumeSub = client.stream("threads.watch", { task_id: seed.threadTaskId, limit: WINDOW_ITEMS, since: snap.seq }, () => {})
      await new Promise((r) => setTimeout(r, 80))
      resumeSub.interrupt()
      await new Promise((r) => setTimeout(r, 30))
      live.thread_reopen_with_since = {
        wireBytes: hostProxy.stats.rxBytes + hostProxy.stats.txBytes,
        wireRxBytes: hostProxy.stats.rxBytes,
        payloadBytes: client.rawPayloadRxBytes,
        durationMs: round(performance.now() - tResume),
      }

      hostProxy.stats.reset()
      client.resetCounters()
      const tPage = performance.now()
      const page = await client.call("threads.page", { task_id: seed.threadTaskId, before: snap.start ?? 100, limit: 200 })
      live.thread_page_older = {
        wireBytes: hostProxy.stats.rxBytes + hostProxy.stats.txBytes,
        wireRxBytes: hostProxy.stats.rxBytes,
        payloadBytes: client.rawPayloadRxBytes,
        items: page.items.length,
        compressionRatio: round(client.rawPayloadRxBytes / Math.max(1, hostProxy.stats.rxBytes), 2),
        durationMs: round(performance.now() - tPage),
      }
      await client.close()
    }

    // Scenario 8: HTTP POST /api/rpc queries with Accept-Encoding: br, gzip
    {
      hostProxy.stats.reset()
      const t0 = performance.now()
      const r1 = await httpRpcCall(hostProxy.port, host.token, "tasks.list", { filter: { _tag: "ByProject", project_id: "proj-core" } })
      const r2 = await httpRpcCall(hostProxy.port, host.token, "threads.page", { task_id: seed.threadTaskId, before: 400, limit: 200 })
      const r3 = await httpRpcCall(hostProxy.port, host.token, "projects.list", { profile_id: "prof-eval" })
      const durationMs = performance.now() - t0
      const decodedBytes = r1.decodedBodyBytes + r2.decodedBodyBytes + r3.decodedBodyBytes
      const wireBodyBytes = r1.wireBodyBytes + r2.wireBodyBytes + r3.wireBodyBytes
      live.http_rpc_queries = {
        wireBytes: hostProxy.stats.rxBytes + hostProxy.stats.txBytes,
        wireRxBytes: hostProxy.stats.rxBytes,
        wireBodyBytes,
        payloadBytes: decodedBytes,
        encodings: [r1.encoding, r2.encoding, r3.encoding],
        compressionRatio: round(decodedBytes / Math.max(1, wireBodyBytes), 2),
        durationMs: round(durationMs),
      }
    }

    await hubRpc.close()

    const matrix = SKIP_MATRIX
      ? null
      : await runOfflineMatrix({ snapshot: capturedSnapshot, liveEvents: capturedLiveEvents, threadSnapshot: capturedThreadSnapshot })

    return {
      meta: { scale: SCALE, windowItems: WINDOW_ITEMS, ...seed, timestamp: new Date().toISOString() },
      live,
      matrix,
    }
  } finally {
    await Promise.all([hostProxy.close(), hubProxy.close(), linkProxy.close()])
    stopTestServer(hub.dataDir)
    stopTestServer(host.dataDir)
  }
}

// ---- Reporting ---------------------------------------------------------------------------------------------------

function printReport(report, baseline) {
  console.log(`\n=== Huntaway Wire-Traffic Evaluation Harness (scale=${report.meta.scale}, total_task_rows=${report.meta.totalTaskRows}) ===`)
  console.log(
    `Seeded: ${report.meta.activeProjectTasks} active-project tasks, ${report.meta.archivedProjectTasks} archived-project tasks, ${report.meta.reviewThreads} review threads, ${report.meta.threadItemCount} thread items.\n`,
  )

  console.log("1. LIVE END-TO-END SCENARIOS (real TCP bytes over the wire)")
  console.log("─".repeat(110))
  const header = `${"Scenario".padEnd(34)} ${"Wire Bytes".padStart(12)} ${"Raw Payload".padStart(12)} ${"Ratio".padStart(7)} ${"ms".padStart(7)}${baseline ? ` ${"vs Baseline".padStart(14)}` : ""}`
  console.log(header)
  console.log("─".repeat(110))
  for (const [name, m] of Object.entries(report.live)) {
    const baseWire = baseline?.live?.[name]?.wireBytes
    const deltaStr = baseline ? ` ${pct(m.wireBytes, baseWire).padStart(14)}` : ""
    const rawStr = m.payloadBytes !== undefined ? fmtBytes(m.payloadBytes).padStart(12) : "-".padStart(12)
    const ratioStr = m.compressionRatio !== undefined ? `${m.compressionRatio}x`.padStart(7) : "-".padStart(7)
    const msStr = m.durationMs !== undefined ? String(m.durationMs).padStart(7) : "-".padStart(7)
    console.log(`${name.padEnd(34)} ${fmtBytes(m.wireBytes).padStart(12)} ${rawStr} ${ratioStr} ${msStr}${deltaStr}`)
  }

  if (report.matrix) {
    console.log("\n2. OFFLINE OPTIMIZATION MATRIX (evaluated on exact captured server payloads)")
    for (const [group, entries] of Object.entries(report.matrix)) {
      console.log(`\n  [${group}]`)
      const vals = Object.values(entries)
      const firstWire = vals[0]?.wireBytes ?? 1
      const currentWire = vals[1]?.wireBytes ?? firstWire
      console.log(
        `  ${"Variant".padEnd(34)} ${"Wire Bytes".padStart(12)} ${"Raw Bytes".padStart(12)} ${"vs Raw".padStart(9)} ${"vs Deflate".padStart(11)} ${"CPU ms".padStart(8)}`,
      )
      console.log(`  ${"─".repeat(92)}`)
      for (const [variant, m] of Object.entries(entries)) {
        const cpuStr = m.cpuMs !== undefined ? String(m.cpuMs).padStart(8) : "-".padStart(8)
        console.log(
          `  ${variant.padEnd(34)} ${fmtBytes(m.wireBytes).padStart(12)} ${fmtBytes(m.rawBytes).padStart(12)} ${pct(m.wireBytes, firstWire).padStart(9)} ${pct(m.wireBytes, currentWire).padStart(11)} ${cpuStr}`,
        )
      }
    }
  }
  console.log("")
}

const result = await runLiveSuite()
if (SAVE_PATH) writeFileSync(SAVE_PATH, `${JSON.stringify(result, null, 2)}\n`)
const baseline = COMPARE_PATH ? JSON.parse(readFileSync(COMPARE_PATH, "utf8")) : null

if (JSON_ONLY) console.log(JSON.stringify(result, null, 2))
else printReport(result, baseline)
