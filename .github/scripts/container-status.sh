#!/usr/bin/env bash
# Run only in a fresh container with networking disabled. Both services use
# the private runtime directory made by the image entrypoint.
set -euo pipefail
[[ $(id -u) != 0 && $(id -u) == "$PUID" && $(id -g) == "$PGID" ]]
[[ $(stat -c %u:%a "$XDG_RUNTIME_DIR") == "$PUID:700" ]]
[[ -w "$HOME" && ! -e "$HOME/.config/botd" && ! -e "$HOME/.local/share/botd" ]]
botd --version
botd-mem --version

botd-mem serve &
memory=$!
botd serve &
daemon=$!
cleanup() {
    kill -TERM "$daemon" "$memory" 2>/dev/null || true
    wait "$daemon" || true
    wait "$memory" || true
}
trap cleanup EXIT

for _ in {1..60}; do
    kill -0 "$daemon" "$memory"
    status=$(botd status)
    if [[ $(grep -cx '  running  yes' <<<"$status") == 2 &&
          $status == *'  sessions no profile'* &&
          $status == *'  kind     managed PostgreSQL, run by botd'* &&
          $status == *'  version  PostgreSQL '* &&
          $status == *'  answers  yes'* &&
          $status != *'  problem  '* ]]; then
        echo "$status"
        exit 0
    fi
    sleep 1
done
echo "$status" >&2
exit 1
