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

Create two private folders on persistent storage **outside the checkout**. Choose a new location. Startup can change ownership of mounted files.

```sh
store="$HOME/botd-store"
mkdir -m 700 "$store" &&
  mkdir -m 700 "$store/home" "$store/projects" &&
  printf 'BOTD_DATA=%s/home\nBOTD_PROJECTS=%s/projects\n' "$store" "$store"
```

Replace the two path settings in `.env` with the printed lines. Run `docker compose config`. For both services, check the host sources for `/home/botd` and `/projects` against the folders you created. Shell variables override `.env`. Stop if either path differs or a port is published.

For the release, `docker compose config --images` should show `ghcr.io/odonckers/botd:0.2.0` for both services.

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

The release example uses Mistral. As the data owner, set `home_dir` to the verified host source for `/home/botd`. The example below uses the folders created above.

```sh
docker compose stop
umask 077
home_dir="$HOME/botd-store/home"
config="$home_dir/.config/botd"
test -d "$home_dir" &&
  mkdir -p "$config/keys" &&
  cp -n config.example.toml "$config/config.toml" &&
  "${EDITOR:-vi}" "$config/keys/mistral" &&
  chmod 600 "$config/keys/mistral"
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

Record the mounts the containers actually use. From the stack directory, run the following before removing or recreating either container.

```sh
docker compose ps -a
docker inspect --format '{{.Name}} {{json .Mounts}}' $(docker compose ps -aq)
```

1. Match each `Destination` of `/home/botd` and `/projects` to its host `Source`. Compare both containers with `docker compose config`. Resolve differences before proceeding. The running stack may use older settings.
2. Wait for work to finish. Run `docker compose stop` and confirm both containers have stopped with `docker compose ps -a`.
3. Copy the recorded host folders, any other persistent mounts, `.env` and the Compose files to encrypted off-host storage. Preserve permissions and ownership. The socket mount at `/run/botd` is temporary. Include [external data](./backup.md#what-a-backup-does-not-hold) separately.

Test the copy on an isolated host with the same image. Point the mounts at the copies and check the resolved paths before starting. Compare bot IDs, open a known conversation and [check each mind](./backup.md#see-the-database) before switching clients. Keep the originals intact.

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

## What runs

The daemon manages PostgreSQL. The memory service runs separately. Both share a private socket directory. The [entrypoint](https://github.com/odonckers/botd/blob/main/docker/entrypoint.sh) starts the programs as your configured container account. Keep the home mount private and put only intended work in the projects mount.

## Further reading

### Check a source build with the OpenAI API

See [model setup](./setup.md#connect-a-model) and the source image's `config.example.toml`. Provider requests can incur charges.

### Test two locations on a Mac

See the [two-location routing test](https://github.com/odonckers/botd/blob/main/docker/test-routing.sh).

### Check memory in a local source image

See the [memory persistence test](https://github.com/odonckers/botd/blob/main/docker/check-memory.sh).
