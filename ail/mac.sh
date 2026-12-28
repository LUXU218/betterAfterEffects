cat > "${RUNNER_TEMP:-/tmp}/run-mac.sh" <<'S'
. ail/common.sh; start mac; bad=0; mkdir -p out
rustup target add aarch64-apple-darwin
run build cargo build --locked --release -p bae --target aarch64-apple-darwin || { say_out build; again; }
cp target/aarch64-apple-darwin/release/bae out/; say_out 0
S
exec bash "${RUNNER_TEMP:-/tmp}/run-mac.sh"
