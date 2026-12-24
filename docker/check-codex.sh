#!/usr/bin/env bash
# A fresh Compose project with no network, no account and no shared data.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
image=${1:?provide a local image built with LOCAL_CODEX=1}
[[ -z ${DOCKER_HOST:-} ]]
case $(docker context show) in default|desktop-linux) ;; *) exit 2 ;; esac
export SECONDARY_IMAGE SECONDARY_CODEX SECONDARY_NETWORK=none SECONDARY_PROFILE=codex-task
SECONDARY_IMAGE=$(docker image inspect --format '{{.Id}}' "$image")
case $(docker image inspect --format '{{.Architecture}}' "$SECONDARY_IMAGE") in
    amd64)
        arch=x86_64
        suffix=x64
        digest=edfc602904a8b44824d8741ee1c38574ba880734157e17181de72aa56deac316
        archive=4+3scHuHLyLkwveuIEifTvBeNJq+P66Y1S/e/b6DhJ07egobs0yjfLqDt4eLgrKHqGjjZOZGPC7D6ExlGWBMqA==
        ;;
    arm64)
        arch=aarch64
        suffix=arm64
        digest=ee3d5dc0b4aa3dd3ad758d580b91dac0e88a464d24e49c4e506d965969bbf6ac
        archive=lC8ru79BqsM45MgS5GD7oRYKucRp7KrKrSPkk9WMecOZPJ2M9HQc/RAHn7kujvevS5UDQG1d+eBAExAvL9jTzg==
        ;;
    *) exit 2 ;;
esac
project="codex-check-$(openssl rand -hex 12)"
tmp=$(mktemp -d /tmp/botd-codex.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT
SECONDARY_CODEX="$tmp/codex"
curl --fail --silent --show-error --max-time 120 --retry 2 \
    "https://registry.npmjs.org/@openai/codex/-/codex-0.179.0-linux-$suffix.tgz" -o "$tmp/cli.tgz"
[[ $(openssl dgst -sha512 -binary "$tmp/cli.tgz" | openssl base64 -A) == "$archive" ]]
tar -xOzf "$tmp/cli.tgz" "package/vendor/$arch-unknown-linux-musl/bin/codex" > "$SECONDARY_CODEX"
[[ $(openssl dgst -sha256 -binary "$SECONDARY_CODEX" | od -An -tx1 | tr -d ' \n') == "$digest" ]]
chmod 0555 "$SECONDARY_CODEX"

compose() {
    docker compose --env-file /dev/null -p "$project" -f docker/codex-local.yaml "$@"
}
inside() {
    compose exec -T -u lab botd "$@"
}
start() {
    compose up --pull never --no-build -d
    cid=$(compose ps -q botd)
    docker inspect "$cid" | jq -e --arg project "$project" '
        .[0] | .HostConfig.NetworkMode == "none" and .HostConfig.LogConfig.Type == "none"
        and (.HostConfig.PortBindings | length == 0)
        and ([.Mounts[] | select(.Type == "bind")] |
             length == 1 and .[0].Destination == "/usr/local/bin/codex" and (.[0].RW | not))
        and ([.Mounts[] | select(.Type == "volume" and (.Name | startswith($project + "_"))) |
              .Destination] | sort == ["/home/botd", "/projects", "/var/lib/owner-cli"])' >/dev/null
    for _ in {1..120}; do
        if inside test -S /run/botd/botd/server.sock 2>/dev/null; then break; fi
        sleep 0.5
    done
    inside test -S /run/botd/botd/server.sock
    [[ $(inside id -u) == 1000 ]]
    [[ $(inside stat -c %u:%a /var/lib/owner-cli) == 1000:700 ]]
    [[ $(inside codex --version) == 'codex-cli 0.179.0' ]]
    if inside codex login status >"$tmp/status" 2>&1; then exit 1; fi
    grep -qF 'Not logged in' "$tmp/status"
    inside botd sessions --json | jq -e '. == []' >/dev/null
    inside botd bots --json | jq -er '.[] | select(.name == "chief") |
        [.id, .standing_thread] | map(select(type == "string" and length > 0)) |
        select(length == 2) | @tsv' >"$tmp/chief"
}
verify() {
    inside botd task "$task" | grep -F 'failed: owner task failed before completion' >/dev/null
    inside botd log --session "$thread" --json >"$tmp/log"
    grep -qF 'the profile is not signed in' "$tmp/log"
    grep -qF 'turn_settled' "$tmp/log"
    inside botd memory list chief >"$tmp/memory"
    test ! -s "$tmp/memory"
}
compose config --quiet
trap 'compose down --volumes; rm -rf "$tmp"' EXIT
start
first=$cid
cp "$tmp/chief" "$tmp/original"
thread=$(cut -f2 "$tmp/original")
inside touch /projects/check/.marker /var/lib/owner-cli/.marker
if inside botd run --bot chief --project /projects/check --wait 'Offline text task' \
    >"$tmp/task" 2>"$tmp/error"; then
    exit 1
else
    test "$?" -eq 1
fi
grep -qF 'owner task failed before completion' "$tmp/error"
task=$(cat "$tmp/task")
[[ "$task" =~ ^[a-f0-9-]{36}$ ]]
verify
echo "The signed-out task failed without writing a memory on $arch."
compose stop
[[ $(docker inspect --format '{{.State.ExitCode}}' "$first") == 0 ]]
compose rm -f
start
[[ "$first" != "$cid" ]]
cmp "$tmp/original" "$tmp/chief"
inside test -f /projects/check/.marker
inside test -f /var/lib/owner-cli/.marker
verify
echo "The bot, thread, failed task, workspace and private CLI volume survived replacement."
