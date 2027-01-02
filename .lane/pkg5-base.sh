# Package 5: the host run's other failures, on the snapshot's parent
# (env/wave5, without this package). Each is expected to fail there too.
export CARGO_TERM_COLOR=never
git fetch -q --depth=1 origin 9d0f3e26f6cb1f95183942ac79dd44896c502eff &&
  git checkout -q -f 9d0f3e26f6cb1f95183942ac79dd44896c502eff || exit 1
git log --oneline -1
cargo test -p xtask --test asset_origin --test foliage_export --test old_street_shots --no-fail-fast > "$LANE_OUT/base.log" 2>&1
echo "== base tests rc=$?"
grep -E "^test |test result|panicked|left:|right:|mean difference" "$LANE_OUT/base.log" | cut -c1-200
cargo clippy -p trino-app-pc --all-targets -- -D warnings > "$LANE_OUT/base-clippy.log" 2>&1
echo "== base clippy trino-app-pc rc=$?"
grep -E -A5 "^error" "$LANE_OUT/base-clippy.log" | head -20
exit 0
