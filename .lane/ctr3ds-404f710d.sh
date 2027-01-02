# The 3DS self-test as ci.yml's two jobs run it, to get the story's goldens.
set -u
rc=0
git fetch -q --depth 1 origin 404f710dab1562b7a2f5dec2af1a52ce3bbe5a82 && git checkout -q -f FETCH_HEAD && git log --oneline -1
docker run --rm -v "$PWD:/w" -w /w devkitpro/devkitarm:latest bash -c '
  set -e
  curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain nightly --component rust-src
  . "$HOME/.cargo/env"
  git config --global --add safe.directory /w
  cargo xtask build 3ds --selftest' > "$LANE_OUT/build.log" 2>&1 || { tail -40 "$LANE_OUT/build.log"; exit 1; }
echo "== build rc=0"
sudo chown -R "$(id -u):$(id -g)" . 
sudo apt-get install -y -qq --no-install-recommends xvfb xauth libopengl0 libegl1 libgl1 libgl1-mesa-dri \
  libfontconfig1 libxkbcommon-x11-0 libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-randr0 \
  libxcb-render-util0 libxcb-xinerama0 libxcb-xkb1 libxcb-shape0 libxcb-cursor0 libdbus-1-3 \
  libglib2.0-0 libxi6 libsm6 libice6 libharfbuzz0b libfribidi0 > "$LANE_OUT/apt.log" 2>&1
cargo xtask emulators setup azahar > "$LANE_OUT/azahar.log" 2>&1 || { tail -30 "$LANE_OUT/azahar.log"; exit 1; }
rc=0
for n in 1; do
  TRINO_EMU_TIMEOUT=900 xvfb-run -a -s "-screen 0 1280x720x24" cargo xtask test 3ds --no-build --new3ds on > "$LANE_OUT/test3ds-$n.log" 2>&1
  r=$?; [ $r = 0 ] || rc=1
  echo "== test 3ds, run $n rc=$r"
  grep -nE "TRINO_TEST|golden frame|not committed|TRINO_HW|^error|FAIL|stalled|timeout" "$LANE_OUT/test3ds-$n.log" | cut -c1-260 | head -30
done
cp target/3ds/story*.png "$LANE_OUT/" 2>/dev/null
cp tests/golden/3ds/actual/*.png "$LANE_OUT/" 2>/dev/null
ls "$LANE_OUT"
exit $rc
