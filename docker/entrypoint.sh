#!/bin/sh
# Runs the container's command as the account PUID and PGID name, never as
# root: botd and its PostgreSQL refuse root. Each start it
#
# - makes that account, named BOTD_USER, with its home in /home/botd,
# - hands it the home folder when another owner has it, /projects when
#   Docker made it for root, and the runtime folder botd and botd-mem share
#   their sockets in,
# - closes ~/.config/botd/keys/ to everyone else, as botd requires of a
#   key file.
set -eu

if [ "$(id -u)" != 0 ]; then
    exec "$@"
fi

uid=${PUID:-1000}
gid=${PGID:-1000}
name=${BOTD_USER:-botd}

if [ "$uid" = 0 ]; then
    echo "botd: PUID is 0, and botd does not run as root. Set PUID to your own user id." >&2
    exit 1
fi

getent group "$gid" >/dev/null || groupadd --gid "$gid" "$name"
taken=$(getent passwd "$uid" | cut -d: -f1)
if [ -z "$taken" ]; then
    useradd --uid "$uid" --gid "$gid" --home-dir "$HOME" --no-create-home --shell /bin/bash "$name"
elif [ "$taken" != "$name" ]; then
    usermod --login "$name" --home "$HOME" --gid "$gid" "$taken"
fi

mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
if [ "$(stat -c %u:%g "$HOME")" != "$uid:$gid" ]; then
    echo "botd: giving $HOME to $name ($uid:$gid)" >&2
    chown -R "$uid:$gid" "$HOME"
fi
if [ -d /projects ] && [ "$(stat -c %u /projects)" = 0 ]; then
    chown "$uid:$gid" /projects
fi
chown "$uid:$gid" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"

keys="$HOME/.config/botd/keys"
if [ -d "$keys" ]; then
    chown -R "$uid:$gid" "$keys"
    chmod -R go-rwx "$keys"
fi

export USER="$name" LOGNAME="$name"
exec setpriv --reuid="$uid" --regid="$gid" --init-groups "$@"
