run() { echo "### $*"; "$@" 2>&1 | grep -vE '^\s*(Compiling|Downloaded|Downloading|Fresh|Checking)|^test .* ok$' | tail -${TAIL:-200}; }
git rev-parse HEAD > ../head
case $1 in
lin)
  run cargo clippy --locked -p bae-model -p bae-ui -p bae-script -p bae-ui-motion --all-targets --no-deps -- -D warnings
  run cargo test --locked -p bae-model
  run cargo test --locked -p bae-ui --lib -- history:: action:: panel:: workbench::
  run cargo test --locked -p bae-ui-motion --lib -- timeline:: viewer:: effects:: panels:: dialogs:: tests::menu tests::says chinese i18n catalog:: essential --skip playback
  ;;
win)
  # Every command there is for layers, three seeds (the committed test takes a sample of them).
  BAE_ONE_UNDO_ALL=1 BAE_ONE_UNDO_SEEDS=1..4 cargo test --locked -p bae-shell --lib -- what_is_done_once --nocapture --test-threads=1 2>&1 | grep -vE '^\s*(Compiling|Downloaded|Downloading)' | tail -700
  ;;
mac)
  # Every command, three seeds: what each step is called; and how long many layers take.
  add() {
    cp ../one_undo.rs ../one_undo_time.rs apps/bae/src/acceptance/
    grep -q '^mod one_undo;' apps/bae/src/acceptance/mod.rs || sed -i '' 's/^mod monkey;$/mod monkey;\nmod one_undo;/' apps/bae/src/acceptance/mod.rs
    sed -i '' 's/^mod one_undo;$/mod one_undo;\nmod one_undo_time;/' apps/bae/src/acceptance/mod.rs
  }
  go() {
    echo "### $1"
    BAE_ONE_UNDO_ALL=1 BAE_ONE_UNDO_SEEDS=1..4 cargo test --locked -p bae-shell --lib -- one_undo $2 --nocapture --test-threads=1 > ../keep/$1.txt 2>&1
    grep -E '^test result|^error|panicked|TIMING|takes .* undos' ../keep/$1.txt
  }
  cp apps/bae/src/acceptance/one_undo.rs ../one_undo.rs; cp tmp-timing.rs ../one_undo_time.rs
  TAIL=60 run cargo clippy --locked -p bae -p bae-shell --all-targets --no-deps -- -D warnings
  add; go after a_menu_command_a_script
  b=$(cat tmp-base); git fetch -q --depth 1 origin $b
  git checkout -q -f $b
  add; go before
  ;;
size)
  for w in after before; do
    [ $w = before ] && { b=$(cat tmp-base); git fetch -q --depth 1 origin $b; git checkout -q -f $b; }
    cargo build --release --locked -p bae 2>&1 | tail -3
    echo "SIZE $w $(stat -f %z target/release/bae)"
  done
  ;;
esac
