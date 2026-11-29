#!/usr/bin/env bash
# Subscribes two made-up devices on a test server (either host), for the push screens of ui-cases.json (HE-141,
# R7.11): "Pixel on Android" and "Firefox on Linux", with their own events. Their endpoints are on 127.0.0.1's port 9
# (discard, closed here), so a Test fails there and nothing is ever sent to a real push service; the second is sent a test, which fails, so the list shows its last
# error. The keys are fresh
# P-256 points and auth secrets made with node's crypto, as a browser's subscription has.
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/push-seed.sh $TMPDIR/demo-env
set -euo pipefail

env=${1:?usage: push-seed.sh <test-server env file or data dir>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
# A subscription's payload: endpoint $1, name $2, events $3 (JSON).
payload() {
  node -e '
    const c = require("crypto")
    const ecdh = c.createECDH("prime256v1")
    ecdh.generateKeys()
    const b64 = (b) => b.toString("base64url")
    const [endpoint, name, events] = process.argv.slice(1)
    console.log(JSON.stringify({ endpoint, keys: { p256dh: b64(ecdh.getPublicKey()), auth: b64(c.randomBytes(16)) }, name, events: JSON.parse(events) }))
  ' "$@"
}

rpc hub.push.subscribe "$(payload http://127.0.0.1:9/push/pixel "Pixel on Android" '{"merge":true,"prompts":"all"}')" > /dev/null
firefox=$(rpc hub.push.subscribe "$(payload http://127.0.0.1:9/push/firefox "Firefox on Linux" '{"review":false,"replies":true}')" |
  node -e 'console.log(JSON.parse(require("fs").readFileSync(0, "utf8")).id)')
# A test push to it fails (nothing listens on port 9), so the list shows its last error.
rpc hub.push.test "{\"id\":\"$firefox\"}" > /dev/null 2>&1 || true
