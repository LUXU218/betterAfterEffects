T=${RUNNER_TEMP//\\//}
cat > "$T/run-win.sh" <<'S'
. ail/common.sh; start win; bad=0; mkdir -p out
case $N in
win2) run motion cargo test --locked -p bae-motion --no-fail-fast ;;
*) run uimotion cargo test --locked -p bae-ui-motion --lib --no-fail-fast ;;
esac
run done true
say_out "$bad"; [ "$bad" = 0 ] || again
S
exec bash "$T/run-win.sh"
