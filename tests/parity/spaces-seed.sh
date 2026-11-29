#!/usr/bin/env bash
# The Spaces screens of ui-cases.json (HE-141, G5.5): a host's Spaces section with a running Space, its viewer, a
# profile's site sign-ins and the Bring sign-ins dialog, on a test server whose Docker and spacesd are fakes and whose
# home is a folder of its own with one fake Chromium profile (cookie names only, no values worth anything), so teleport
# never reads this machine's browsers.
#
#   tests/parity/spaces-seed.sh home <dir>      # makes <dir>, a home with a fake Chromium profile ("Person 1")
#   node scripts/fake-spacesd.mjs &             # prints `port <n>`
#   HOME=<dir> XDG_CONFIG_HOME=<dir>/.config HUNTAWAY_FAKE_SPACESD_PORT=<n> \
#     scripts/test-server.sh --demo --no-agents --fake-docker > $TMPDIR/spaces-env
#   tests/parity/spaces-seed.sh $TMPDIR/spaces-env   # a Space "Lab", running; a sign-in on the Default profile;
#                                                    # example.com brought into the Space
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)

if [ "${1:-}" = home ]; then
  home=${2:?usage: spaces-seed.sh home <dir>}
  [ ! -e "$home" ] || [ -z "$(ls -A "$home")" ] || { echo "$home isn't empty" >&2; exit 2; }
  chromium="$home/.config/chromium"
  mkdir -p "$chromium/Default"
  echo '{"profile":{"info_cache":{"Default":{"name":"Person 1"}}}}' > "$chromium/Local State"
  sqlite3 "$chromium/Default/Cookies" <<'SQL'
CREATE TABLE meta(key TEXT, value TEXT);
INSERT INTO meta VALUES ('version', '24');
CREATE TABLE cookies(host_key TEXT, name TEXT, encrypted_value BLOB DEFAULT x'', value TEXT, path TEXT DEFAULT '/',
  expires_utc INTEGER DEFAULT 0, is_secure INTEGER DEFAULT 1, is_httponly INTEGER DEFAULT 1, samesite INTEGER DEFAULT 0,
  top_frame_site_key TEXT DEFAULT '');
INSERT INTO cookies(host_key, name, value) VALUES
  ('.github.com', 'user_session', 'fake'), ('github.com', '_gh_sess', 'fake'), ('.github.com', 'logged_in', 'yes'),
  ('accounts.google.com', 'SID', 'fake'), ('.google.com', 'NID', 'fake'),
  ('.example.com', 'theme', 'dark'),
  ('news.ycombinator.com', 'user', 'fake');
SQL
  exit 0
fi

env=${1:?usage: spaces-seed.sh <test-server env file or data dir> | home <dir>}
rpc() { "$root/apps/server/bin/huntaway" rpc --env "$env" "$@"; }
field() { node -e 'let v=JSON.parse(require("fs").readFileSync(0,"utf8"));for(const k of process.argv[1].split("."))v=v[k];console.log(v)' "$1"; }

[ "$(rpc spaces.status | field docker.available)" = true ] || { echo "no Docker: start the server with --fake-docker" >&2; exit 1; }
rpc spaces.create '{"name":"Lab","claude_config_id":null,"codex_config_id":null,"direct":false}' > /dev/null
for _ in $(seq 300); do
  [ "$(rpc spaces.status | field spaces.0.state)" = running ] && break
  sleep 0.1
done
[ "$(rpc spaces.status | field spaces.0.state)" = running ] || { echo "the Space didn't start: $(rpc spaces.status)" >&2; exit 1; }
profile=$(rpc profiles.list | field 0.id)
rpc signIns.create "{\"profile_id\":\"$profile\",\"url\":\"https://github.com/login\",\"username\":\"octo-test\",\"password\":\"not-a-secret\",\"label\":\"Test account\"}" > /dev/null
# One teleport brought in (its cookie is a plain row, so nothing is decrypted and no keyring is asked), for the
# dialog's Brought in list.
space=$(rpc spaces.status | field spaces.0.id)
rpc teleport.bring "{\"id\":\"$space\",\"browser\":\"chromium\",\"profile\":\"Default\",\"sites\":[\"example.com\"],\"wipe_after\":\"day\"}" > /dev/null
