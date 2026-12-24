#!/usr/bin/env bash
# Exercise the memory service in a disposable, project-scoped Compose home.
set -euo pipefail
cd "$(dirname "$0")/.."
export LAB_IMAGE=${1:?provide a local botd image}
docker image inspect "$LAB_IMAGE" >/dev/null
export BOTD_DATA=home BOTD_PROJECTS=projects BOTD_NAME=memory-test
export BOTD_USER=lab PUID=1500 PGID=1500 TZ=Etc/UTC BOTD_VERSION=latest
unset COMPOSE_PROFILES COMPOSE_ENV_FILES COMPOSE_PROJECT_NAME
project="memcheck-$(openssl rand -hex 12)"
compose() {
    docker compose --env-file /dev/null -p "$project" -f docker/compose.yaml -f docker/routing.yaml "$@"
}
memory() {
    compose exec -T -u lab botd-mem "$@"
}
start() {
    compose up --no-deps --no-build --pull never -d botd-mem
    for _ in {1..60}; do
        if memory test -S /run/botd/botd-mem/memory.sock 2>/dev/null; then
            memory botd memory check /run/botd/botd-mem/memory.sock
            return
        fi
        sleep 0.5
    done
    echo "Memory socket unavailable" >&2
    exit 1
}
request() {
    memory curl --silent --show-error --max-time 10 --unix-socket /run/botd/botd-mem/memory.sock \
        -H "Memory-Agent: $1" "${@:2}"
}
verify() {
    request scout --fail "$url/$id" | jq -e '.content == "Compose memory check"' >/dev/null
    test "$(request writer -o /dev/null -w '%{http_code}' "$url/$id")" = 404
}

compose config --quiet
trap 'compose down --volumes' EXIT
start
url=http://localhost/v1/memories
id=$(request scout --fail -H 'Content-Type: application/json' --data '{"kind":"fact","content":"Compose memory check"}' "$url" | jq -er .id)
[[ "$id" =~ ^[a-f0-9-]{36}$ ]]
verify
compose down
start
verify
echo "The memory survived container replacement and stayed private to the original mind."
