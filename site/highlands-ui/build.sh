#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
OUT_DIR="$SITE_DIR/public/highlands"
JS_OUT_DIR="$SITE_DIR/components/blood-ui"

if [ -d "/opt/homebrew/opt/lld/bin" ]; then
  export PATH="/opt/homebrew/opt/lld/bin:$PATH"
fi
if [ -d "/opt/homebrew/opt/llvm/bin" ]; then
  export PATH="/opt/homebrew/opt/llvm/bin:$PATH"
fi

cd "$SCRIPT_DIR"

if [ ! -f "package.lock" ]; then
  blood pkg lock
fi
blood pkg fetch

blood check
blood test

mkdir -p "$OUT_DIR" "$JS_OUT_DIR"

TMP_WASM="$(mktemp -t highlands-ui.XXXXXX.wasm)"
trap 'rm -f "$TMP_WASM"' EXIT

blood build highlands_ui \
  --emit cdylib \
  --target wasm32-unknown-unknown \
  --release \
  --opt z \
  -o "$TMP_WASM"

gzip -9 -c "$TMP_WASM" > "$OUT_DIR/highlands.wasm.gz"
rm -f "$OUT_DIR/highlands.wasm"

# Copy canonical pkg/ui/web/js runtime modules from the fetched Blood cache.
UI_WEB_DIR="$(dirname "$(grep -l 'name: "ui.web"' "$HOME/.cache/blood/pkgs"/*/package.blood | head -n 1)")"
if [ ! -d "$UI_WEB_DIR/js" ]; then
  echo "ERROR: could not locate cached ui.web js/ directory" >&2
  exit 1
fi
for f in abi.js editor.js host.js render.js trap.js window.js; do
  install -m 644 "$UI_WEB_DIR/js/$f" "$JS_OUT_DIR/$f"
done

echo "Built $OUT_DIR/highlands.wasm.gz ($(wc -c < "$OUT_DIR/highlands.wasm.gz") bytes, raw $(wc -c < "$TMP_WASM") bytes)"
echo "Copied ui.web JS modules into $JS_OUT_DIR/"
