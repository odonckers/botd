---
title: Run botd in Docker
description: Run botd on a Linux host or NAS with Docker Compose. Check both services, keep credentials private and rehearse recovery on a separate host.
---

Use the [release image](https://github.com/odonckers/botd/releases/tag/v0.2.0) with its own Compose files. For `botd serve` and paired devices, use a [source image](#build-the-image-yourself) on a separate host.

## What you need

Use a Linux host or NAS with Docker Compose and Git. Run `docker compose version`. Check `docker compose ls -a` and `docker ps -a` for existing installations. The stack uses fixed container names. A different folder alone cannot isolate it.

## Get the files

Start in a private directory. Stop if any command fails.

```sh
umask 077
git clone --depth 1 --branch v0.2.0 https://github.com/odonckers/botd botd-release &&
  cd botd-release/docker &&
  sed 's/^BOTD_VERSION=.*/BOTD_VERSION=0.2.0/' env.example > .env
```

## Set it up

Run `id -u` and `id -g` as the account that will own the files. Set `PUID` and `PGID` in `.env` to those values. Use a non-root account. Keep `BOTD_USER=me` for the commands below. Choose a stable `BOTD_NAME` for addresses like `chief@nas`.

Keep the default paths for this first run. Use fresh folders on persistent storage. Startup can change ownership of mounted files.

```sh
mkdir -m 700 data projects
docker compose config --images
docker compose config
```

Check that both images use `ghcr.io/odonckers/botd:0.2.0`. Confirm the mounts point to the new folders and no ports are published. Shell variables override `.env`. Resolve any mismatch before starting.

## Start it

```sh
docker compose pull && docker compose up -d --no-build
docker compose ps
docker compose exec -T -u me botd botd status
docker compose exec -T -u me botd bot --version
```

Wait for `running  yes` under the daemon, database and memory service. Repeat the status check while PostgreSQL initializes. If a service keeps restarting, inspect `docker compose logs --tail 50` privately. Check folder ownership and the image tag first.

A missing model profile does not prevent these checks. Run `docker compose stop` to pause the stack and `docker compose start` to resume it.

## Give the bots a model

The release example uses Mistral. For a new stack, stop both services and prepare the files as the data owner.

```sh
docker compose stop
umask 077
mkdir -p data/.config/botd/keys
cp -n config.example.toml data/.config/botd/config.toml
"${EDITOR:-vi}" data/.config/botd/keys/mistral
chmod 600 data/.config/botd/keys/mistral
```

Save only the key in the editor. Keep it out of `.env`, command arguments and Git. Review the model and provider in the copied configuration. Keep the release's harness setting.

```sh
docker compose start
docker compose exec -T -u me botd bot config check
```

Wait for the [service checks](#start-it) to pass. Run `docker compose exec -T -u me botd bot bots` and look for `chief`. Listing bots does not test a provider request.

## Reach it from your other machines

Use the [release SSH route](https://github.com/odonckers/botd/blob/v0.2.0/docs/docker.md#reach-it-from-your-other-machines) with `bot bridge`. Verify the SSH host key first. Only use an account you already trust to control Docker. That permission can give control of the host.

For a source image and source client, use the same route with `botd bridge` inside the container. Check the route with `botd --host nas bots`, replacing `nas` with your host alias.

## Reach it from a phone

Use a source image for paired TCP. Set [the listener](./configuration.md#server) inside the container to `0.0.0.0:7443`. In the source Compose file, enable the commented port mapping under `botd`. Replace the example host IP with the host's private network address. Restrict the firewall to intended clients.

Check `docker compose config` for the exact host IP before running `docker compose up -d --no-build --pull never`. Restart botd if you changed only its settings. Run `docker compose exec -u me botd botd pair --role observer --address "$ADDRESS"` with `ADDRESS` set to the private host and port. Follow [pairing instructions](./commands.md#botd-pair).

## Back up

Wait for work to finish. Run `docker compose stop` and confirm both containers have stopped with `docker compose ps -a`. Copy `data/`, `projects/`, `.env` and the Compose file together to encrypted off-host storage. Preserve ownership and permissions. Include any other mounts. See [backup coverage](./backup.md#what-a-backup-does-not-hold) for external services.

Test the copy on an isolated host with the same image. Check mount paths before starting. Compare bot IDs and read a known conversation. Keep the original folders intact.

## Upgrade

[Back up](#back-up) first. Test the target image and its matching files against a separate copy. Reapply your settings and repeat the health checks. If checks fail, stop the test stack and run `docker compose start` from the unchanged original directory.

## Build the image yourself

Use a clean source checkout on a separate Docker host. From the checkout root, run these commands.

```sh
umask 077
cd docker && test ! -e .env &&
  sed 's/^BOTD_VERSION=.*/BOTD_VERSION=local/' env.example > .env
```

Repeat [folder setup](#set-it-up) and expect both image tags to be `local`. Confirm the commands are `botd serve` and `botd-mem serve`.

```sh
docker compose up -d --build --pull never
docker compose exec -T -u me botd botd status
```

Look for both daemon and database running and memory answering. Use `botd` for client commands and the source configuration example. Keep this stack separate from the release.

### Check a source build with the OpenAI API

For an optional [model connection](./setup.md#connect-a-model), use the OpenAI example in `config.example.toml`. Store its key in the file the example names. Restart the stack and run `docker compose exec -T -u me botd botd config check`. A real prompt sends data to the provider and may incur charges.

## Test two locations on a Mac

From the source checkout root, run `bash docker/test-routing.sh` with Docker Desktop on the `desktop-linux` context and `DOCKER_HOST` unset. The disposable test checks pairing and stable identities after container replacement. It needs Bash, Git, Compose, Rust, `timeout` and `uuidgen`.

## Check memory in a local source image

With Bash, jq and OpenSSL, run `bash docker/check-memory.sh ghcr.io/odonckers/botd:local` from the checkout root. The test checks persistence and isolation in a disposable project.

## What runs

The daemon manages PostgreSQL. The memory service runs separately. Both share a private socket directory. The [entrypoint](https://github.com/odonckers/botd/blob/main/docker/entrypoint.sh) starts the programs as your configured container account. Keep the home mount private and put only intended work in `projects/`.
