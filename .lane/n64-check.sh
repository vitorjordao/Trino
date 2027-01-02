# The walk's recording on the four targets with one command (the joined head a4f4d466).
# The name makes the lane provision the N64's toolchain and images.
set -e
rustup toolchain install nightly-2026-11-18 --profile minimal -c rust-src
docker run --rm devkitpro/devkitarm:latest tar -C /opt -ch devkitpro | sudo tar -C /opt -x
export DEVKITPRO=/opt/devkitpro DEVKITARM=/opt/devkitpro/devkitARM
sudo apt-get install -y -qq --no-install-recommends xauth libopengl0 libegl1 libgl1 libgl1-mesa-dri libfontconfig1 \
  libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-randr0 libxcb-render-util0 libxcb-xinerama0 libxcb-xkb1 \
  libxcb-shape0 libxcb-cursor0 libdbus-1-3 libglib2.0-0 libxi6 libsm6 libice6 libharfbuzz0b libfribidi0
cargo xtask emulators setup azahar
(cd tools/web-test && npm ci && npx playwright install --with-deps chromium)
export TRINO_ARES=docker
xvfb-run -a -s "-screen 0 1280x720x24" \
  cargo xtask replay check examples/old-street/walk.trec --platforms pc,n64,3ds,web > "$LANE_OUT/check.txt" 2>&1 && r=0 || r=$?
grep -hE "TRINO_REPLAY|^replay|^error|STACK" "$LANE_OUT/check.txt" | cut -c1-300 | tail -30
exit $r
