# The walk's .3dsx (devkitPro copied out of its container) replaying its recording in Azahar.
set -e
rustup toolchain install nightly-2026-11-18 --profile minimal -c rust-src
docker run --rm devkitpro/devkitarm:latest tar -C /opt -ch devkitpro | sudo tar -C /opt -x
ls /opt/devkitpro /opt/devkitpro/tools/bin | head -60
export DEVKITPRO=/opt/devkitpro DEVKITARM=/opt/devkitpro/devkitARM
sudo apt-get install -y -qq --no-install-recommends xauth libopengl0 libegl1 libgl1 libgl1-mesa-dri libfontconfig1 \
  libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-randr0 libxcb-render-util0 libxcb-xinerama0 libxcb-xkb1 \
  libxcb-shape0 libxcb-cursor0 libdbus-1-3 libglib2.0-0 libxi6 libsm6 libice6 libharfbuzz0b libfribidi0
cargo xtask emulators setup azahar
TRINO_EMU_TIMEOUT=3600 TRINO_EMU_IDLE=3600 xvfb-run -a -s "-screen 0 1280x720x24" \
  cargo xtask replay run examples/old-street/walk.trec --platform 3ds --shot "$LANE_OUT/3ds.png" > "$LANE_OUT/replay.txt" 2>&1 && r=0 || r=$?
grep -hE "TRINO_REPLAY|^replay|^error|\[3ds\]" "$LANE_OUT/replay.txt" | cut -c1-300 | tail -30
ls -l target/3ds/trino.3dsx
exit $r
