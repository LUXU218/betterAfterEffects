cargo test --locked -p bae-ui-motion --lib --no-run > "$OUT/build.txt" 2>&1 || { tail -60 "$OUT/build.txt"; exit 1; }
E=$(grep -o 'target[^)]*bae_ui_motion[^)]*exe' "$OUT/build.txt" | tail -1 | tr '\\' '/'); E="$PWD/$E"; echo "exe $E, built at $SECONDS s"
export BAE_GREYS=$(cygpath -w "$OUT/greys.txt"); : > "$OUT/greys.txt"; end=$((SECONDS + 1500)); cd crates/bae-ui-motion
one() { n=0; bad=0; while [ $SECONDS -lt $end ]; do n=$((n+1)); timeout 240 "$E" project_ footage_status auto_reload menu thumbnails followed_frames viewer_frames > "$OUT/run-$1.txt" 2>&1 || { bad=$((bad+1)); cp "$OUT/run-$1.txt" "$OUT/bad-$1-$n.txt"; grep -a "^test .*FAILED\|over frame\|panicked" "$OUT/run-$1.txt" | sort -u | head -6; }; done; echo "PROCESS $1: $n runs, $bad with a failure"; }
for i in 1 2 3; do one $i & done; wait
grep -a "DECODER\|CARD\|PANEL" "$OUT/greys.txt" | head -60; echo "wrong after the decoder: $(grep -ac DECODER "$OUT/greys.txt"), on the card: $(grep -ac CARD "$OUT/greys.txt"), in the panel: $(grep -ac PANEL "$OUT/greys.txt")"
awk '/looked at/ {k=$1" "$5" "$6; if ($4 > m[k]) m[k]=$4} END {for (k in m) {split(k,a," "); s[a[2]]+=m[k]} for (x in s) print "looked at least at", s[x], x}' "$OUT/greys.txt"
ls "$OUT"/bad-* 2>/dev/null | wc -l; true
