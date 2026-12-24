#!/bin/sh
# Run from the repository root with sh site/test-install.sh.
set -eu

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export HOME="$root/home" TMPDIR="$root" PATH="$root/tools:$PATH"
export BOTD_INSTALL_DIR="$HOME/test bin" BOTD_MAN_DIR="$HOME/manual"
bin=$BOTD_INSTALL_DIR
man=$BOTD_MAN_DIR/man1
src=$root/release
mkdir -p "$root/tools" "$src" "$bin" "$man"

cat > "$root/tools/curl" <<'CURL'
#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
case "$3" in
  */botd-*.tar.gz) cp "$TMPDIR/archive" "$2" ;;
  */botd-*.tar.gz.sha256) cp "$TMPDIR/checksum" "$2" ;;
  *) exit 1 ;;
esac
CURL
chmod +x "$root/tools/curl"

pack() {
  tar -czf "$root/archive" -C "$src" "$@"
  if command -v sha256sum >/dev/null; then
    sha256sum "$root/archive" > "$root/checksum"
  else
    shasum -a 256 "$root/archive" > "$root/checksum"
  fi
}

install_release() {
  sh site/public/install.sh > "$root/log" 2>&1
}

reject() {
  if install_release; then
    cat "$root/log"
    echo "unexpected success for $1" >&2
    exit 1
  fi
  grep -Fq "$2" "$root/log" || { cat "$root/log"; exit 1; }
  grep -qx original "$bin/botd"
}

printf 'original\n' > "$bin/botd"
for cmd in botd bot botmemd; do
  printf '#!/bin/sh\necho "%s 0.2.0"\n' "$cmd" > "$src/$cmd"
  chmod +x "$src/$cmd"
done
pack botd bot botmemd
BOTD_VERSION=v0.2.0 install_release
for cmd in botd bot botmemd; do
  test -x "$bin/$cmd"
  cmp "$src/$cmd" "$bin/$cmd"
done
grep -q 'bot --help' "$root/log"
if grep -Eq 'botd (serve|ask)|botd-mem' "$root/log"; then exit 1; fi
install_release

printf 'original\n' > "$bin/botd"
printf 'unrelated\n' > "$bin/bot"
reject collision "$bin/bot already exists"
grep -qx unrelated "$bin/bot"
mv "$bin/bot" "$root/unrelated"
mv "$bin/botmemd" "$root/memory"
pack botd bot
reject 'missing memory server' 'regular botmemd'
test ! -e "$bin/bot"
pack botd botmemd
reject 'missing client' 'regular bot'
pack botd
reject 'daemon alone without serve' 'neither a complete bundle'
pack bot botmemd
reject 'missing daemon' 'regular botd'
ln -s "$root/unrelated" "$bin/bot"
pack botd bot botmemd
reject 'client symlink' 'refusing to replace'
test -L "$bin/bot"
rm "$bin/bot"
mv "$root/unrelated" "$bin/bot"
mv "$root/memory" "$bin/botmemd"

printf '#!/bin/sh\necho "  serve    Run the daemon"\n' > "$src/botd"
mkdir -p "$src/man/man1"
echo manual > "$src/man/man1/botd.1"
echo keep > "$man/bot.1"
echo keep > "$man/bot-other.1"
pack botd man
echo wrong > "$root/checksum"
reject checksum 'checksum mismatch'
echo unrelated > "$src/man/man1/bot.1"
pack botd man
reject 'unrelated page' 'unexpected manual page'
grep -qx keep "$man/bot.1"
rm "$src/man/man1/bot.1"
pack botd man
ln -s "$bin/bot" "$man/botd.1"
reject 'manual symlink' 'refusing to replace'
grep -qx unrelated "$bin/bot"
rm "$man/botd.1"
install_release
grep -q 'botd serve' "$root/log"
cmp "$bin/botd" "$src/botd"
grep -qx unrelated "$bin/bot"
cmp "$bin/botmemd" "$src/botmemd"
grep -qx manual "$man/botd.1"
grep -qx keep "$man/bot.1"
grep -qx keep "$man/bot-other.1"
echo 'installer tests passed'
