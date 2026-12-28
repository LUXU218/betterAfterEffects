cat > "${RUNNER_TEMP:-/tmp}/run-lin.sh" <<'S'
. ail/common.sh; start lin; bad=0
run vector cargo clippy --locked -p bae-vector --all-targets --no-deps -- -D warnings
run vectorrender cargo clippy --locked -p bae-vector --features render --all-targets --no-deps -- -D warnings
run motion cargo test --locked -p bae-motion --no-fail-fast
say_out half
run ui cargo test --locked -p bae-ui-motion --lib --no-fail-fast
run done true
say_out "$bad"; [ "$bad" = 0 ] || again
S
exec bash "${RUNNER_TEMP:-/tmp}/run-lin.sh"
