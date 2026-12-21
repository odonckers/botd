---
title: Run botd in Docker
description: Run botd, its database and botd-mem in Docker Compose on a NAS or any always-on machine, give its bots a model provider, and reach it from your other machines.
---

Run botd with Docker Compose on a machine you would rather not install software on, such as a NAS. The stack is two containers made from one image: `botd`, which runs its own PostgreSQL inside it, and `botd-mem`, the [memory server](https://github.com/odonckers/botd-mem). Its bots think with a model provider you choose, such as Mistral or any OpenAI-compatible service. Nothing in the image needs Claude Code or a sign-in.

## What you need

- Docker with Compose v2. `docker compose version` prints its version.
- An API key from a model provider, or an OpenAI-compatible server on your network, such as Ollama.
- SSH to the machine, to reach botd from your other machines.

## Get the files

The stack is three files in the [`docker/`](https://github.com/odonckers/botd/tree/main/docker) folder of the repository. Put them in a folder of their own:

```sh
mkdir botd && cd botd
for file in compose.yaml env.example config.example.toml; do
  curl -fsSLO "https://raw.githubusercontent.com/odonckers/botd/main/docker/$file"
done
cp env.example .env
```

A NAS's Docker app usually calls a Compose file a project. Make the project in this folder, or paste `compose.yaml` into the app and keep `.env` in the folder the app gives the project.

## Set it up

`.env` holds every setting the stack reads:

| Variable | Default | Meaning |
| --- | --- | --- |
| `BOTD_NAME` | `nas` | The daemon's name, the part after the `@` in `chief@nas`. |
| `BOTD_USER` | `botd` | Your name on the daemon, as in `me@nas`. botd runs as this account inside the container. It may not be the name of a bot. |
| `PUID`, `PGID` | `1000` | The user and group that own the data folders. Run `id` on the machine as the user whose files these are. Never `0`: botd does not run as root. |
| `BOTD_DATA` | `./data` | Settings, the database and memories. This is the folder to back up. |
| `BOTD_PROJECTS` | `./projects` | The folders bots work in, seen as `/projects` inside the container. |
| `BOTD_VERSION` | `latest` | The image's tag: a release, such as `0.2.0`, or `latest`. |
| `TZ` | `Etc/UTC` | Your time zone, such as `America/New_York`. |

Put each folder on your storage pool, not on the system disk, and make it as the `PUID` user so that it is theirs.

## Give the bots a model

Copy the starting config into the data folder and put your API key beside it, alone in its file:

```sh
mkdir -p data/.config/botd/keys
cp config.example.toml data/.config/botd/config.toml
printf '%s' "your-api-key" > data/.config/botd/keys/mistral
```

The example uses Mistral's API. For Fireworks AI or any other OpenAI-compatible service, use the commented `[providers.fireworks]` table instead. A provider's `model` is the model bots run on when they name none. [Harnesses](./harnesses.md#the-botd-harness) says how a provider and a profile fit together.

A key file must be readable by botd's account only. The container makes sure of that each time it starts: it gives everything in `keys/` to that account and closes it to everyone else.

## Start it

```sh
docker compose up -d
docker compose logs
```

The logs end with each container serving on its socket:

```text
botd-mem  | botd-mem: serving on /run/botd/botd-mem/memory.sock
botd     | botd: serving on /run/botd/botd/server.sock
```

The first start writes [chief](./configuration.md#chief), the default bot. To use it on the machine itself, run it in the container as your account, the `BOTD_USER` from `.env`:

```sh
docker compose exec -u me botd botd ask "hello"
docker compose exec -u me botd botd status     # botd, its database and the memory server
docker compose exec -u me botd man botd-ask     # the manual page of a command
```

## Reach it from your other machines

On each machine that should reach the daemon, add a host whose [bridge](./commands.md#botd-bridge) runs `botd bridge` in the container over SSH, in `~/.config/botd/config.toml`:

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

A phone has no SSH bridge, so it connects over TCP with TLS, after pairing once. Have botd listen inside the container, in `data/.config/botd/config.toml`:

```toml
[server]
listen = ["0.0.0.0:7443"]
```

Publish the port in `compose.yaml`, under the `botd` service. Bind it to the machine's tailnet address, from `tailscale ip -4`, so it is not open on your LAN:

```yaml
    ports:
      - "100.64.0.12:7443:7443"
```

Then restart the stack and make a code:

```sh
docker compose up -d
docker compose exec -u me botd botd pair --address nas.tailnet.ts.net:7443
```

The phone app scans the QR code. On a laptop, run the `botd host add` command it printed instead of adding a bridge. Each code works once; `botd devices` lists what is paired and `botd devices revoke` cuts one off. [`botd pair`](./commands.md#botd-pair) has the rest.

## Upgrade

```sh
docker compose pull
docker compose up -d
```

Set `BOTD_VERSION` to a release to stay on it. The image runs PostgreSQL 16. A database belongs to the major version of PostgreSQL that made it, so an image that moves to a new major version will say so in its release notes, and botd stops and names both versions rather than open a database it cannot read.

## Back up

Everything the stack keeps is in `BOTD_DATA`. `botd backup` writes a copy of the database, which is safe to take while botd runs:

```sh
docker compose exec -u me botd botd backup
```

The backup is in `data/.local/share/botd/backups/`. Copy it off the machine: a backup beside the data it protects does not survive losing the disk. A snapshot of the whole data folder works too, taken while the stack is stopped. [Back up and restore](./backup.md) has the rest.

## Build the image yourself

From a clone of the repository, Compose builds the image from source when you ask:

```sh
docker compose -f docker/compose.yaml up -d --build
```

This compiles botd, which takes many minutes on a NAS's processor. Released images come from the release's own Linux binaries, for Intel and Arm.

## Test two locations on a Mac

Use a clean clone on a Mac with Docker Desktop running on the `desktop-linux` context, Compose v5, Git, Bash, `timeout`, `uuidgen` and Rust from `rust-toolchain.toml`. Leave `DOCKER_HOST` unset. The first build needs internet access. Run this from the repository root.

```sh
bash docker/test-routing.sh
```

The script validates `docker/compose.yaml` with test settings and builds the image from the Git commit at `HEAD`. It prints the commit and image ID. The published `latest` image with digest starting `9829bd19e20f` lacks `botd-mem` and rejects `botd serve`. The source build uses the repository's Dockerfile and its pinned memory server.

Each location gets a separate Compose project with fresh volumes for the home, projects and sockets. The override in `docker/routing.yaml` gives the containers unique names, disables restarts and publishes TLS on a temporary port on `127.0.0.1`. Check for PostgreSQL running and memory answering in both status reports.

The host Rust client [pairs](./specs/wire/tcp.md#pairing) as an observer, keeps its credentials in memory and reconnects with each pinned certificate. The default bot is private, so the client [resolves each exact address](./specs/wire/contacts.md#choose-a-bot) and opens its standing thread. Expect `Opened chief@lab-nas` and `Opened chief@lab-local`. The bots and their standing threads must have different IDs. The last check points the first connection at the second daemon and expects a certificate rejection. No prompt or provider key is needed.

If startup fails, check `docker context show`, `docker info` and the service logs printed by the script. Rerun the same command to start fresh. On exit the script runs `down -v` for its two projects and keeps the image. After a hard stop, match the printed project names against `docker compose ls -a`. For each matching project, set `project` to its full `botd-test-…` name and run the following from the repository root.

```sh
if [[ $project =~ ^botd-test-[0-9a-f-]{36}-lab-(nas|local)$ ]]; then
  BOTD_DATA=home BOTD_PROJECTS=projects LAB_IMAGE=botd-lab:$(git rev-parse HEAD) \
    docker --context desktop-linux compose --env-file /dev/null -p "$project" \
    -f docker/compose.yaml -f docker/routing.yaml down -v
fi
```

## What runs

- **botd**, in the `botd` container, which starts PostgreSQL 16 as its own child process, on a Unix socket only. See [`[store]`](./configuration.md#store).
- **botd-mem**, in the `botd-mem` container, built into the image from its own repository.
- **A shared folder in memory**, `/run/botd`, where the two containers keep their sockets. It is gone when the stack stops.
- **The entrypoint**, [`docker/entrypoint.sh`](https://github.com/odonckers/botd/blob/main/docker/entrypoint.sh), which runs before each container's command. It makes the `BOTD_USER` account from `PUID` and `PGID`, gives it the data folder when another owner has it and `/projects` when Docker made it for root, closes `keys/`, and runs the command as that account. It leaves nothing running.

Inside the container, botd uses the same paths as on any Linux machine, under the home folder `/home/botd`, which is `BOTD_DATA`. [Configuration](./configuration.md#directory-layout) lists them.
