# Lane relief (#368): lint only, with env/wave5's one-line editor fix in the
# snapshot (the base's editor tests do not compile without it).
rc=0
run() { echo "=== $*"; "$@"; r=$?; echo "=== rc=$r ($*)"; [ $r -eq 0 ] || rc=1; }
run cargo clippy --workspace --all-targets -- -D warnings
run cargo clippy --workspace --all-targets --features trino-core/trace -- -D warnings
exit $rc
