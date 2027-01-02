# Lane cascades (#379): the lint job, then ci.yml's web job (the `cascades`
# self-test step in the browsers, WebGL2 and WebGPU).
sudo apt-get update -qq && sudo apt-get install -y -qq libasound2-dev libudev-dev pulseaudio > /dev/null || exit 1
cargo fmt --all --check; f=$?
cargo clippy --workspace --all-targets -- -D warnings; a=$?
cargo clippy --workspace --all-targets --features trino-core/trace -- -D warnings; tr=$?
cargo clippy -p trino-render-wgpu -p trino-platform-web -p trino-app-web -p trino-net --target wasm32-unknown-unknown -- -D warnings; w=$?
rustup toolchain install nightly --profile minimal --component rust-src && cargo +nightly check -Zbuild-std=core,alloc --target armv6k-nintendo-3ds -p trino-platform-3ds -p castle64 -p showcase --release; d=$?
cargo xtask scene check; s=$?
cargo xtask agents check; g=$?
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium firefox webkit) || exit 1
cargo xtask build web --release || exit 1
pulseaudio --start --exit-idle-time=-1
pactl load-module module-null-sink sink_name=trino
TRINO_SKIP_BROWSER_INSTALL=1 TRINO_WEB_TIMEOUT=1500 TRINO_WEB_FIREFOX_HEADED=1 xvfb-run -a cargo xtask test web --no-build
r=$?
cp -r target/web-test "$LANE_OUT/" 2>/dev/null
echo "fmt $f clippy $a trace $tr wasm $w 3ds $d scene $s agents $g web $r"
exit $((f + a + tr + w + d + s + g + r))
