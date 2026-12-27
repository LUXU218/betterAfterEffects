#!/bin/bash
# Pictures of the plug-in market's panel, drawn without a window (docs/spec/ui-shell.md): a catalog
# of what is in plugins/market, signed with a key made for it, served on this computer.
#   tools/market/pictures.sh <bae> <folder for the pictures>
# <bae> has to be compiled with BAE_MARKET_CATALOG=http://127.0.0.1:8137/catalog.signed and
# BAE_MARKET_KEY, the public half of $MARKET_KEY_FILE (`cargo xtask update-key --key <file>`).
set -e
bae=$(realpath "$1"); mkdir -p "$2"; out=$(realpath "$2"); here=$(mktemp -d)
export BAE_HOME=$here/home
mkdir -p "$here/market"
for plugin in plugins/market/*/; do
  "$bae" plugin pack "$plugin" --out "$here" > /dev/null
done
for package in "$here"/*.baeplugin; do
  "$bae" plugin release-entry "$package" --market "$here/market"
done
BAE_MARKET_KEY=$BAE_MARKET_KEY cargo xtask market --dir "$here/market" --key "$MARKET_KEY_FILE"
(cd "$here/market" && exec python3 -m http.server --bind 127.0.0.1 8137 > "$here/server.log" 2>&1) &
server=$!; trap 'kill $server' EXIT; sleep 1
"$bae" plugin search
later=$(printf '|%.0s' $(seq 150)) # (The catalog and its pictures are there by then.)
picture() { # name, size, language, where to click
  local click=
  [ -z "${4:-}" ] || click="$later$4,down|$4,up"
  BAE_LANG=$3 BAE_SMOKE_SIZE=$2 BAE_SMOKE_PANELS=plugin_market@$2 BAE_SMOKE_SCALE=${SCALE:-2} BAE_SMOKE_POINTER=$click \
    BAE_SMOKE_SCREENSHOT=$out/$1.bmp "$bae" --headless --smoke-test 260 > "$out/$1.txt" 2>&1 || cat "$out/$1.txt"
}
picture found 1060x720 zh-CN
"$bae" plugin install org.bae.halftone; "$bae" plugin install org.bae.crt-screen; "$bae" plugin install org.bae.duotone
"$bae" plugin disable org.bae.duotone
picture found-installed 1060x720 zh-CN
picture one 1060x720 zh-CN 896,132
picture installed 1060x720 zh-CN 90,50
picture found-en 1060x720 en
picture narrow 620x720 zh-CN
cat "$here/server.log" | tail -5
