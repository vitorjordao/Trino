# The palette lane (#367, #188): lints for every target, the workspace's
# tests, the editor's palette test, the fuzz seeds and, against
# env/surface-ready, that the repository's own bakes did not change.
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web -p trino-net --target wasm32-unknown-unknown -- -D warnings; c=$?
rustup toolchain install nightly-2026-11-18 --component rust-src >/dev/null 2>&1
cargo +nightly-2026-11-18 check -Zbuild-std=core,alloc -Zjson-target-spec --target platforms/n64/mips-nintendo64-none.json -p trino-app-n64 --release; d=$?
cargo +nightly-2026-11-18 check -Zbuild-std=core,alloc --target armv6k-nintendo-3ds -p trino-platform-3ds -p castle64 -p showcase --release; e=$?
# TRINO_BLESS writes only goldens that do not exist yet.
TRINO_BLESS=1 cargo test --no-fail-fast --workspace > "$LANE_OUT/tests.txt" 2>&1; f=$?
grep -E "test result: FAILED|^test .*FAILED|panicked at|^error" -A8 "$LANE_OUT/tests.txt" | head -150
cargo test -p trino-editor a_surface_palette -- --ignored --test-threads=1 > "$LANE_OUT/editor.txt" 2>&1; g=$?
grep -E "test result|panicked at|^error|assert" -A5 "$LANE_OUT/editor.txt" | tail -20
mkdir -p "$LANE_OUT/seeds" "$LANE_OUT/evidence"
cargo xtask fuzz seeds tpal tmdl; h=$?
git ls-files --others --exclude-standard fuzz/seeds | while read -r s; do
  mkdir -p "$LANE_OUT/seeds/$(basename "$(dirname "$s")")"; cp "$s" "$LANE_OUT/seeds/$(basename "$(dirname "$s")")/"
done
git checkout -q -- fuzz/seeds
find target crates -path "*evidence*" -name "*palette*.png" -exec cp {} "$LANE_OUT/evidence/" \; 2>/dev/null
base=1ddc038595d142bc8d0a06999ff648c5d9e99fe5
git fetch -q --depth=1 origin "$base" && git worktree add -q ../base FETCH_HEAD; i=$?
here=$PWD
for tree in "$here" "$here/../base"; do
  cd "$tree" || continue
  for p in pc n64 web; do cargo xtask assets $p > "$LANE_OUT/assets.log" 2>&1 || { tail -5 "$LANE_OUT/assets.log"; i=1; }; done
done
cd "$here"
for p in pc n64 web; do
  echo "== baked $p against $base"; diff -rq ../base/target/assets/$p target/assets/$p | head -20 | tee -a "$LANE_OUT/baked.txt"
done
echo "fmt $a clippy $b wasm $c n64 $d 3ds $e tests $f editor $g seeds $h base $i"; exit $((a + b + c + d + e + f + g + h + i))
