#!/usr/bin/env bash
# Sets a test server's telemetry (either host) for the host page's Telemetry screen of ui-cases.json (HE-141, R7.11): a
# ClickHouse at 127.0.0.1's port 9 (discard, closed here), so sending fails at once and the section shows Retrying with
# the error, and nothing is sent anywhere. A user and a password are saved, the logs at "warn" and agents' events off.
#
#   scripts/test-server.sh --demo --no-agents > $TMPDIR/demo-env
#   tests/parity/telemetry-seed.sh $TMPDIR/demo-env
set -euo pipefail

env=${1:?usage: telemetry-seed.sh <test-server env file or data dir>}
root=$(cd "$(dirname "$0")/../.." && pwd)
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }

rpc admin.updateTelemetry '{"patch":{"url":"http://127.0.0.1:9","database":"huntaway","user":"huntaway_host","password":"not-a-secret","logs":"warn","agents":false}}' > /dev/null
