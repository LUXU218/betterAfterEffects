# common.sh: sourced by lin.sh, mac.sh, win.sh. A job that fails says so in tmp/ail-<n>-out and waits 15 minutes for another source in tmp/ail-src.
say_out() { # name: out/log so far
  local h t c; cp "$LOG" out/log.txt 2>/dev/null; h=$(git hash-object -w "$LOG"); t=$(printf '100644 blob %s\tout.txt\n' "$h" | git mktree)
  c=$(git -c user.name=ci -c user.email=ci@example.invalid commit-tree "$t" -m "result $1"); git push -qf origin "$c:refs/heads/tmp/ail-$N-out"; }
again() {
  local old new i src=tmp/ail-src; old=$(git rev-parse HEAD);
  for i in $(seq 60); do
    git fetch -q --depth 1 origin $src; new=$(git rev-parse FETCH_HEAD)
    if [ "$new" != "$old" ]; then git checkout -q -f --detach "$new"; echo "### new source"; exec bash "ail/${N%%[0-9]*}.sh"; fi
    sleep 15
  done; echo "no new source"; exit 1; }
start() { N=${GITHUB_REF_NAME#tmp/ail-}; case $N in $1*) ;; *) N=$1;; esac; LOG=${RUNNER_TEMP:-/tmp}/ail-$N.txt; LOG=${LOG//\\//}; : > "$LOG"; }
run() { local n=$1 r; shift; echo "### $n"; "$@" 2>&1 | tee -a "$LOG"; r=${PIPESTATUS[0]}; echo "RESULT $n $r" | tee -a "$LOG"; [ "$r" = 0 ] || bad=1; return "$r"; }
