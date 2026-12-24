#!/bin/sh
# Installs botd from a GitHub release of odonckers/botd.
#
#   curl -fsSL https://botd.sh/install.sh | sh
#
# It downloads the archive for this machine, checks it against the release's
# SHA-256, and copies the commands into $XDG_BIN_HOME, or ~/.local/bin
# when that is unset, and their manual pages into share/man/man1 beside that
# folder, where `man` looks for the command on PATH. It never uses sudo.
#
# Settings, as environment variables:
#   BOTD_VERSION      A release, such as 0.2.0. The latest when unset.
#   BOTD_INSTALL_DIR  Where the commands go. Wins over XDG_BIN_HOME.
#   BOTD_MAN_DIR      Where the manual pages go, as a folder holding man1.
#                     The share/man folder beside the command's when unset.
#
# Pass them to sh, not curl:
#   curl -fsSL https://botd.sh/install.sh | BOTD_VERSION=0.2.0 sh
#
# The source is site/public/install.sh in https://github.com/odonckers/botd.

# Everything is in functions, called on the last line, so a download cut off
# part way runs nothing.

set -eu

repo="https://github.com/odonckers/botd"

say() {
  printf 'botd: %s\n' "$*"
}

fail() {
  printf 'botd: %s\n' "$*" >&2
  exit 1
}

need() {
  command -v "$1" > /dev/null 2>&1 || fail "needs $1, which is not installed"
}

# Prints the release target for this machine: darwin-arm64, darwin-x64,
# linux-arm64 or linux-x64.
target() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Darwin)
      os=darwin
      # A shell under Rosetta reports x86_64 on an Arm Mac. Take the Arm build.
      if [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2> /dev/null || true)" = 1 ]; then
        arch=arm64
      fi
      ;;
    Linux)
      os=linux
      # The Linux builds link glibc.
      if ldd --version 2>&1 | grep -qi musl; then
        fail "the Linux builds need glibc, and this system uses musl. Build from source: $repo#install"
      fi
      ;;
    *) fail "no build for $os. botd runs on macOS and Linux." ;;
  esac
  case "$arch" in
    x86_64 | amd64) arch=x64 ;;
    arm64 | aarch64) arch=arm64 ;;
    *) fail "no build for $arch. Build from source: $repo#install" ;;
  esac
  printf '%s-%s\n' "$os" "$arch"
}

# download <url> <file>
download() {
  if command -v curl > /dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -fsSL -o "$2" "$1"
  elif command -v wget > /dev/null 2>&1; then
    wget --https-only -q -O "$2" "$1"
  else
    fail "needs curl or wget"
  fi
}

# Prints the SHA-256 of a file.
sha256() {
  if command -v sha256sum > /dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  elif command -v shasum > /dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d ' ' -f 1
  else
    fail "needs sha256sum or shasum to check the download"
  fi
}

check_destination() {
  if [ -L "$1" ] || { [ -e "$1" ] && [ ! -f "$1" ]; }; then
    fail "refusing to replace $1: expected a regular file"
  fi
}

cleanup() {
  rm -rf "$tmp"
  if [ -n "$stage" ]; then rm -rf "$stage"; fi
  if [ -n "$pages" ]; then rm -rf "$pages"; fi
}

main() {
  need uname
  need tar
  need mktemp

  target="$(target)"
  version="${BOTD_VERSION:-}"
  version="${version#v}"
  if [ -n "$version" ]; then
    base="$repo/releases/download/v$version"
  else
    base="$repo/releases/latest/download"
  fi

  if [ -n "${BOTD_INSTALL_DIR:-}" ]; then
    dir="$BOTD_INSTALL_DIR"
  elif [ -n "${XDG_BIN_HOME:-}" ]; then
    dir="$XDG_BIN_HOME"
  else
    [ -n "${HOME:-}" ] || fail "HOME is not set. Set BOTD_INSTALL_DIR."
    dir="$HOME/.local/bin"
  fi

  tmp="$(mktemp -d)"
  stage=
  pages=
  trap cleanup EXIT
  trap 'exit 1' HUP INT TERM

  archive="botd-$target.tar.gz"
  say "downloading ${version:-the latest release} for $target"
  download "$base/$archive" "$tmp/$archive" ||
    fail "could not download $base/$archive"
  download "$base/$archive.sha256" "$tmp/$archive.sha256" ||
    fail "could not download $base/$archive.sha256"

  want="$(cut -d ' ' -f 1 < "$tmp/$archive.sha256")"
  got="$(sha256 "$tmp/$archive")"
  if [ "${#want}" -ne 64 ] || [ "$want" != "$got" ]; then
    fail "checksum mismatch for $archive: expected $want, got $got"
  fi

  mkdir -p "$tmp/out"
  tar -xzf "$tmp/$archive" -C "$tmp/out"

  # Both layouts can report 0.2.0. A partial bundle is never a combined CLI.
  commands=botd
  for cmd in bot botmemd; do
    if [ -e "$tmp/out/$cmd" ] || [ -L "$tmp/out/$cmd" ]; then
      commands="botd bot botmemd"
    fi
  done

  mkdir -p "$dir"
  stage=$(mktemp -d "$dir/.botd.XXXXXXXX")
  for cmd in $commands; do
    src="$tmp/out/$cmd"
    if [ ! -f "$src" ] || [ ! -s "$src" ] || [ -L "$src" ]; then
      fail "$archive needs a regular $cmd"
    fi
    check_destination "$dir/$cmd"
    if [ "$cmd" != botd ] && [ -f "$dir/$cmd" ]; then
      if ! cmp -s "$src" "$dir/$cmd" || [ ! -x "$dir/$cmd" ]; then
        fail "$dir/$cmd already exists. Choose a separate BOTD_INSTALL_DIR."
      fi
    fi
    cp "$src" "$stage/$cmd"
    chmod 755 "$stage/$cmd"
    "$stage/$cmd" --help > "$tmp/$cmd.help" || fail "cannot run $cmd --help"
  done
  if [ "$commands" = botd ]; then
    grep -Eq '^[[:space:]]+serve([[:space:]]|$)' "$tmp/botd.help" ||
      fail "$archive has neither a complete bundle nor a botd serve command"
  fi

  if [ -d "$tmp/out/man/man1" ]; then
    man_dir="${BOTD_MAN_DIR:-$(dirname "$dir")/share/man}"
    mkdir -p "$man_dir/man1"
    pages=$(mktemp -d "$man_dir/man1/.botd.XXXXXXXX")
    for page in "$tmp/out/man/man1/"*.1; do
      if [ ! -f "$page" ] || [ -L "$page" ]; then
        fail "invalid manual page in $archive"
      fi
      case "${page##*/}" in
        botd.1 | botd-*.1) ;;
        *) fail "unexpected manual page in $archive: ${page##*/}" ;;
      esac
      check_destination "$man_dir/man1/${page##*/}"
      cp "$page" "$pages/"
    done
    mv -f "$pages/"*.1 "$man_dir/man1/"
    say "installed the manual pages in $man_dir/man1"
  fi

  # Publish companions first. Rename the daemon last so running copies survive.
  if [ "$commands" != botd ]; then
    for cmd in bot botmemd; do
      if [ ! -f "$dir/$cmd" ]; then
        ln "$stage/$cmd" "$dir/$cmd"
      fi
    done
  fi
  mv -f "$stage/botd" "$dir/botd"
  installed="$("$dir/botd" --version 2> /dev/null || true)"
  say "installed ${installed:-botd}: $commands in $dir"

  case ":${PATH:-}:" in
    *":$dir:"*)
      for cmd in $commands; do
        found="$(command -v "$cmd" 2> /dev/null || true)"
        if [ -n "$found" ] && [ "$found" != "$dir/$cmd" ]; then
          say "$found comes first on PATH, so '$cmd' runs that one, not $dir/$cmd"
        fi
      done
      ;;
    *)
      say "$dir is not on PATH. Add this line to your shell's startup file:"
      # shellcheck disable=SC2016 # $PATH stays literal for the user to paste.
      printf '\n  export PATH="%s:$PATH"\n\n' "$dir"
      ;;
  esac

  if [ "$commands" = botd ]; then
    if ! command -v botd-mem > /dev/null 2>&1; then
      say "for memory, install botd-mem separately: https://botd.sh/install/#install-the-memory-server"
    fi
    say "next: run 'botd --help' or start the daemon with 'botd serve'"
  else
    say "next: run 'botd --help' and 'bot --help'. The memory server is botmemd."
  fi
  say "Docs: https://botd.sh"
}

main "$@"
