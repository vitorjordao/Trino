# Parallax (#366) before "ready": lint, then the whole suite.
fail=0
run() { echo "=== $*"; "$@"; rc=$?; echo "=== exit $rc"; [ $rc = 0 ] || fail=1; }
run cargo fmt --all --check
run cargo clippy --keep-going --workspace --all-targets -- -D warnings
run cargo clippy -p trino-app-web --target wasm32-unknown-unknown -- -D warnings
run cargo xtask scene check
run cargo xtask assets check
run cargo test --workspace --exclude trino-platform-pc --exclude trino-editor --exclude xtask --no-fail-fast
run cargo test -p trino-platform-pc --features gamepad --no-fail-fast
run cargo test -p trino-editor -p xtask --no-fail-fast
exit $fail
