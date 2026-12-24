---
title: Run botd in Docker
description: Start the published botd image with its matching Docker Compose files, check PostgreSQL and memory, and test a source build separately.
---

For a new installation, use the [v0.2.0 release](https://github.com/odonckers/botd/releases/tag/v0.2.0) on Linux AMD64 or ARM64. The same image runs two services, `botd` with managed PostgreSQL and a separate memory server. Neither publishes a port.

Already running botd? Keep your existing files and data together. [Back up](#back-up) before changing versions. For a disposable test of current source, skip to [Test two locations on a Mac](#test-two-locations-on-a-mac).

## What you need

- Docker with Compose v2 or later. Check with `docker compose version`.
- A model provider only when you want a bot to answer. You can check the services without a key.

## Get the files

Start in a directory where you can create a new `botd` folder. Check that the `botd` project name and both `container_name` values in the [release Compose file](https://github.com/odonckers/botd/blob/v0.2.0/docker/compose.yaml) are free on that machine. The Git tag has a leading `v`. The image tag in `.env` omits it.

```sh
mkdir botd && cd botd && (
  set -e
  version=0.2.0
  for file in compose.yaml env.example config.example.toml; do
    curl -fsSLO "https://raw.githubusercontent.com/odonckers/botd/v$version/docker/$file"
  done
  sed "s/^BOTD_VERSION=.*/BOTD_VERSION=$version/" env.example > .env
)
```

A NAS's Docker app usually calls a Compose file a project. Make the project in this folder, or paste `compose.yaml` into the app and keep `.env` in the folder the app gives the project.

## Set it up

`.env` holds every setting the stack reads:

| Variable | Starting value | Meaning |
| --- | --- | --- |
| `BOTD_NAME` | `nas` | The daemon's name, the part after the `@` in `chief@nas`. |
| `BOTD_USER` | `me` | Your name on the daemon, as in `me@nas`. botd runs as this account inside the container. It may not be the name of a bot. |
| `PUID`, `PGID` | `1000` | The user and group that own the data folders. Run `id` on the machine as the user whose files these are. Never `0`: botd does not run as root. |
| `BOTD_DATA` | `./data` | Settings, the database and memories. This is the folder to back up. |
| `BOTD_PROJECTS` | `./projects` | The folders bots work in, seen as `/projects` inside the container. |
| `BOTD_VERSION` | `0.2.0` | Keep this image tag paired with the files from `v0.2.0`. |
| `TZ` | `Etc/UTC` | Your time zone, such as `America/New_York`. |

Put each folder on your storage pool, not on the system disk, and make it as the `PUID` user so that it is theirs.

## Start it

With the default folder names, run these commands from the directory containing `.env`.

```sh
mkdir -p data projects
docker compose config --images
```

Both services should use `ghcr.io/odonckers/botd:0.2.0`. If another tag appears, check `.env` and unset any shell variable named `BOTD_VERSION` before continuing.

```sh
docker compose pull
docker compose up -d --no-build
docker compose logs
```

Wait for both services to report that they are serving on their sockets. Replace `me` with your `BOTD_USER` if you changed it.

```sh
docker compose exec -u me botd botd status
docker compose exec -u me botd bot --version
```

The daemon, database and memory server should each report `running  yes`. The CLI should print `bot 0.2.0`. The first start can report `no profile` until you configure a model. To stop the stack and keep the data folders, run `docker compose down`.

## Give the bots a model

Stop the new stack with `docker compose down` before adding a provider. For Mistral, copy the release example and save your key in the file opened by the editor.

```sh
mkdir -p data/.config/botd/keys
cp config.example.toml data/.config/botd/config.toml
(umask 077 && "${EDITOR:-vi}" data/.config/botd/keys/mistral)
```

The example uses Mistral's API. For Fireworks AI or any other OpenAI-compatible service, use the commented `[providers.fireworks]` table instead. A provider's `model` is the model bots run on when they name none. Leave the `harness` value exactly as it appears in the v0.2.0 example.

A key file must be readable by botd's account only. The container makes sure of that each time it starts: it gives everything in `keys/` to that account and closes it to everyone else.

Start the stack again.

```sh
docker compose up -d --no-build
docker compose logs
```

Once both sockets are ready, list the bots with the release CLI. Expect `chief` as the default bot.

```sh
docker compose exec -u me botd bot bots
```

Use the release's [Docker guide](https://github.com/odonckers/botd/blob/v0.2.0/docs/docker.md#reach-it-from-your-other-machines) for SSH access. The client command in this image is `bot`.

## Reach it from your other machines

**[Source builds](#build-the-image-yourself) only.** On each machine that should reach the daemon, add a host whose [bridge](./commands.md#botd-bridge) runs `botd bridge` in the container over SSH, in `~/.config/botd/config.toml`:

```toml
[hosts.nas]
routes = [{ kind = "bridge", command = ["ssh", "nas", "docker", "exec", "-i", "-u", "me", "botd", "botd", "bridge"] }]
```

Then `botui --host nas` opens the TUI on the daemon there, and `botd --host nas ask "hello"` asks it a question. Name a project by its path inside the container, as `botd --host nas new --project /projects/site`.

- **SSH without prompts.** The bridge cannot ask for a password. Use a key in your SSH agent.
- **Docker without `sudo`.** The SSH user must be able to run `docker`. `ssh nas docker ps` shows whether it can: on most systems, add the user to the `docker` group. When `docker` is not on the `PATH` of a command run over SSH, give its full path in the route.
- **Over Tailscale.** Install Tailscale on the machine, from its package or app store, or as the `tailscale/tailscale` container with host networking. Then `nas` in the route is its Tailscale name, and the daemon is reachable wherever you are, with no port open to the internet.

botd opens no port of its own until you ask it to, as below.

## Reach it from a phone

**[Source builds](#build-the-image-yourself) only.** The v0.2.0 image has no paired TCP listener. A phone connects over TCP with TLS after pairing once. Have botd listen inside the container, in `data/.config/botd/config.toml`:

```toml
[server]
listen = ["0.0.0.0:7443"]
```

Publish the port in `compose.yaml`, under the `botd` service. Bind it to the machine's tailnet address, from `tailscale ip -4`, so it is not open on your LAN:

```yaml
    ports:
      - "100.64.0.12:7443:7443"
```

From the checkout's `docker/` directory, restart the stack and make a code.

```sh
docker compose up -d
docker compose exec -u me botd botd pair --address nas.tailnet.ts.net:7443
```

The phone app scans the QR code. On a laptop, run the `botd host add` command it printed instead of adding a bridge. Each code works once; `botd devices` lists what is paired and `botd devices revoke` cuts one off. [`botd pair`](./commands.md#botd-pair) has the rest.

## Upgrade

Check the target release's migration notes first. Back up your data, compare its Compose and example files with your own, and carry your settings forward. Change the image tag and its matching files together. Pulling an image alone leaves the old service commands in place.

## Back up

Everything the stack keeps is in `BOTD_DATA`. In v0.2.0, `bot backup` writes a copy of the database, which is safe to take while botd runs:

```sh
docker compose exec -u me botd bot backup
```

For current source, use `botd backup` in place of `bot backup`. The backup is in `data/.local/share/botd/backups/`. Copy it off the machine: a backup beside the data it protects does not survive losing the disk. A snapshot of the whole data folder works too, taken while the stack is stopped. [Back up and restore](./backup.md) has the rest.

## Build the image yourself

Current source uses `botd serve` and `botd-mem serve`. The v0.2.0 image cannot run those commands. Use a separate checkout and a Docker host without the release stack. Set `BOTD_VERSION=local` in the checkout's `docker/.env` so later Compose commands keep using the local build. From the checkout root, run

```sh
docker compose -f docker/compose.yaml up -d --build --pull never
```

This compiles botd, which takes many minutes on a NAS's processor. Released images come from the release's own Linux binaries, for Intel and Arm.

### Check a source build with the OpenAI API

Use a disposable stack with its own empty data and project folders. In the checkout's `docker/config.example.toml`, the commented `openai` example uses Chat Completions at `https://api.openai.com/v1`. Copy just those two tables into `$BOTD_DATA/.config/botd/config.toml`, uncomment them and choose a model enabled for your API project. Store the API key alone in `$BOTD_DATA/.config/botd/keys/openai`, readable only by the service account. Keep the key out of Compose variables, command arguments and logs. Signing in to the ChatGPT app does not configure this API key.

Run the commands below from the checkout's `docker/` directory. Substitute your `BOTD_USER` for `me`. Restarting the stack interrupts its sessions. Wait for both services and the database to answer before each question. The two questions send data to OpenAI and can incur API charges. Use synthetic data and an approved budget.

```sh
docker compose restart
docker compose exec -T -u me botd botd config check
docker compose exec -T -u me botd botd status
docker compose exec -T -u me botd botd ask --mode once 'My marker is SAPPHIRE731. Reply with just the marker.'
docker compose exec -T -u me botd botd sessions --asks
```

Save the full session ID. After the first answer, restart both services and use that same ID in place of `SESSION`.

```sh
docker compose restart
docker compose exec -T -u me botd botd status
docker compose exec -T -u me botd botd ask --mode once --resume SESSION 'What was my marker?'
docker compose exec -T -u me botd botd log --session SESSION --limit 1000 --json
```

Check for the original marker, one thread, two prompts, two replies and two settled turns. A shutdown can append a session stop event. A missing answer needs inspection before another request. This checks the configured model and its session history. Test other providers separately.

## Test two locations on a Mac

Use a clean clone on a Mac with Docker Desktop running on the `desktop-linux` context. Linux also works with the `default` context and a local Unix socket. Install Compose, Git, Bash, `timeout`, `uuidgen` and Rust from `rust-toolchain.toml`. Leave `DOCKER_HOST` unset. The first build needs internet access. Run this from the repository root.

```sh
bash docker/test-routing.sh
```

The script validates `docker/compose.yaml` with test settings and builds the image from the Git commit at `HEAD`. It prints the commit and image ID. To check a local image you already built from the same source, pass its name, for example `bash docker/test-routing.sh botd-local:check`. This skips the image build. The published `0.2.0` image with digest starting `9829bd19e20f` lacks `botd-mem` and rejects `botd serve`. The source build uses the repository's Dockerfile and its pinned memory server.

Each location gets a separate Compose project with fresh volumes for the home, projects and sockets. The override in `docker/routing.yaml` gives the containers unique names, disables restarts and publishes TLS on a temporary port on `127.0.0.1`. Check for PostgreSQL running and memory answering in both status reports.

The host Rust client [pairs](./specs/wire/tcp.md#pairing) as an observer, keeps its credentials in memory and reconnects with each pinned certificate. The default bot is private, so the client [resolves each exact address](./specs/wire/contacts.md#choose-a-bot) and opens its standing thread. Expect `Opened chief@lab-nas` and `Opened chief@lab-local`. The bots and their standing threads must have different IDs. The client rejects a connection to the other daemon with the original certificate pin.

The script removes both sets of containers, keeps their volumes and starts them again. Even if the published ports change, the original observer credentials and pins must still work. Each bot and its standing thread must have the same IDs as before. The client checks certificate rejection in the opposite direction too. Look for `Both pairings, bot identities and standing threads survived container replacement`. This rehearsal exercises two containerized daemons. It sends no model prompt and needs no provider key.

If startup fails, check `docker context show`, `docker info` and the service logs printed by the script. Rerun the same command to start fresh. On exit the script runs `down -v` for its two projects and keeps the image. After a hard stop, match the printed project names against `docker compose ls -a`. For each matching project, set `project` to its full `botd-test-…` name and run the following from the repository root. On Linux replace `desktop-linux` with `default`.

```sh
if [[ $project =~ ^botd-test-[0-9a-f-]{36}-lab-(nas|local)$ ]]; then
  BOTD_DATA=home BOTD_PROJECTS=projects LAB_IMAGE=botd-lab:$(git rev-parse HEAD) \
    docker --context desktop-linux compose --env-file /dev/null -p "$project" \
    -f docker/compose.yaml -f docker/routing.yaml down -v
fi
```

## What runs

- **botd**, in the `botd` container, which starts PostgreSQL 16 as its own child process, on a Unix socket only. See [`[store]`](./configuration.md#store).
- **Memory server**, which shares a socket directory with the daemon. Current source calls it `botd-mem`.
- **A shared folder in memory**, `/run/botd`, where the two containers keep their sockets. It is gone when the stack stops.
- **The entrypoint**, [`docker/entrypoint.sh`](https://github.com/odonckers/botd/blob/main/docker/entrypoint.sh), which runs before each container's command. It makes the `BOTD_USER` account from `PUID` and `PGID`, gives it the data folder when another owner has it and `/projects` when Docker made it for root, closes `keys/`, and runs the command as that account. It leaves nothing running.

Inside the container, botd uses the same paths as on any Linux machine, under the home folder `/home/botd`, which is `BOTD_DATA`. [Configuration](./configuration.md#directory-layout) lists them.


## Check memory in a local source image

From a clean botd checkout with Docker Compose v2, Bash, jq and OpenSSL, run
the following commands. They build locally and leave the published image unchanged.

```sh
docker build -t botd-local:check -f docker/Dockerfile .
bash docker/check-memory.sh botd-local:check
```

The check starts only the memory service in a new Compose project. It writes a
record, replaces the container, then checks that the original mind can still
read it and a different mind cannot. The check removes its own volumes on exit.
This covers memory persistence independently of provider access and bot pairing.

## Check a signed-out Codex task from source

To test the experimental [owner task profile](./harnesses.md#run-a-standalone-text-task),
use a clean checkout on a private Docker engine with Linux AMD64 or ARM64
containers. The default build omits this adapter. The build argument applies
only when compiling the daemon from source. Keep the CLI and its login
outside the build context.

With Bash, Compose v2, curl, OpenSSL, tar and jq, run the following commands
from the repository root.

```sh
docker build -f docker/Dockerfile --build-arg LOCAL_CODEX=1 -t botd-codex:check .
bash docker/check-codex.sh botd-codex:check
```

The script downloads the matching Linux Codex 0.179.0 package, checks the
archive and executable digests and mounts just the executable read-only.
It uses `docker/codex-local.yaml` with networking and container logging
disabled. A fresh project keeps the database, workspace and CLI home in
separate volumes. The daemon and memory service run as the same non-root
account. Clients connect with `docker compose exec` through local sockets.

Leave the disposable project signed out. The check expects a failed task
and an empty memory. It replaces the container, verifies the bot and thread
identities, task failure and persistent files, then removes its own volumes.
This checks refusal and recovery. It cannot establish live inference, account
compatibility or communication between bots.
