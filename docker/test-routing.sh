#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Never use a remote Docker context. The host client connects to loopback.
case "$(uname -s)" in
    Darwin) context=desktop-linux ;;
    Linux) context=default ;;
    *) echo "Use local Docker on macOS or Linux" >&2; exit 1 ;;
esac
if [[ $(docker context show) != "$context" || -n ${DOCKER_HOST:-} ]]; then
    echo "Use the local $context context with DOCKER_HOST unset" >&2
    exit 1
fi
export DOCKER_CONTEXT=$context
[[ $(docker context inspect --format '{{.Endpoints.docker.Host}}') == unix://* ]]
unset COMPOSE_PROJECT_NAME COMPOSE_PROFILES COMPOSE_ENV_FILES
export BOTD_USER=lab PUID=1000 PGID=1000 TZ=Etc/UTC BOTD_VERSION=latest
export BOTD_DATA=/tmp/example-home BOTD_PROJECTS=/tmp/example-projects BOTD_NAME=lab-nas
base=(docker compose --env-file /dev/null -f docker/compose.yaml)
"${base[@]}" config --images

if [[ $# == 0 ]]; then
    revision=$(git rev-parse HEAD)
    echo "Building botd from $revision"
    export LAB_IMAGE=botd-lab:$revision
    # The two stages unpack into the same Cargo registry cache.
    git archive "$revision" | timeout 1800 docker build --output type=cacheonly --target botd-mem -f docker/Dockerfile -
    git archive "$revision" | timeout 1800 docker build -t "$LAB_IMAGE" -f docker/Dockerfile -
elif [[ $# == 1 && -n $1 ]]; then
    export LAB_IMAGE=$1
else
    echo "Usage: bash docker/test-routing.sh [local-image]" >&2
    exit 2
fi
docker image inspect --format '{{.Id}}' "$LAB_IMAGE"
timeout 600 cargo build --locked -p botd-client --example docker_routing

export BOTD_DATA=home BOTD_PROJECTS=projects
id=$(uuidgen | tr '[:upper:]' '[:lower:]')
[[ $id =~ ^[0-9a-f-]{36}$ ]]
run=botd-test-$id
scratch=$(mktemp -d)
compose() {
    timeout 90 "${base[@]}" -p "$run-$BOTD_NAME" -f docker/routing.yaml "$@"
}
cleanup() {
    result=$?
    for BOTD_NAME in lab-nas lab-local; do
        compose down -v || result=1
    done
    rm -f "$scratch/progress"
    rmdir "$scratch"
    exit "$result"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

healthy() {
    [[ $(grep -c 'running  yes' <<<"$1") == 2 && $1 == *'answers  yes'* ]]
}

start() {
    compose up -d --no-build --pull never
    local status
    for _ in {1..30}; do
        # The entrypoint creates the lab account after the container starts.
        if status=$(compose exec -T -u lab botd botd status 2>&1) && healthy "$status"; then
            break
        fi
        sleep 1
    done
    echo "$status"
    if ! healthy "$status"; then
        compose logs --tail 15 >&2
        exit 1
    fi
    compose ps
    [[ $(compose ps --format '{{.Name}}' botd) == "$run-$BOTD_NAME-botd" ]]
    [[ $(compose ps --format '{{.Name}}' botd-mem) == "$run-$BOTD_NAME-mem" ]]
    address=$(compose port botd 7443)
    [[ $address =~ ^127\.0\.0\.1:[0-9]+$ ]]
    [[ $(timeout 10 docker port "$run-$BOTD_NAME-botd") == "7443/tcp -> $address" ]]
    [[ -z $(timeout 10 docker port "$run-$BOTD_NAME-mem") ]]
}

addresses=()
for BOTD_NAME in lab-nas lab-local; do
    echo "$run-$BOTD_NAME"
    compose config -q
    compose run --rm -T --no-deps botd sh -ec '
        mkdir -p ~/.config/botd
        cat > ~/.config/botd/config.toml' <<'TOML'
[server]
listen = ["0.0.0.0:7443"]

[providers.local]
api = "openai"
base_url = "http://127.0.0.1:1/v1"
model = "offline"

[profiles.lab]
harness = "botd"
provider = "local"
TOML
    start
    addresses+=("$address")
done

# Keep pairing codes in a pipe and credentials in the client. Only the
# client's public progress lines reach tee. Do not recycle a port or issue
# another code to reconnect after the containers are gone.
recreate() {
    for BOTD_NAME in lab-nas lab-local; do
        compose exec -T -u lab botd botd pair --role observer --json
    done
    for _ in {1..45}; do
        if grep -Fxq 'Ready for container replacement' "$scratch/progress" 2>/dev/null; then
            for BOTD_NAME in lab-nas lab-local; do
                compose down >&2
                start >&2
                printf '"%s"\n' "$address"
            done
            return
        fi
        sleep 1
    done
    echo "Client did not confirm both pinned connections" >&2
    exit 1
}
recreate | timeout 240 cargo run --locked --offline -p botd-client --example docker_routing -- "${addresses[@]}" |
    tee "$scratch/progress"
