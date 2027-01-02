# Lane paint (#372): the base N64's image and self-test with and without this lane
# (env/wave4 at f0a8ba81), and the 3DS self-test in Azahar on both tiers, after the
# painted-mask probe's fix.
rc=0
sudo apt-get install -y -qq --no-install-recommends pulseaudio xvfb xauth libopengl0 libegl1 libgl1 libgl1-mesa-dri libfontconfig1 libxkbcommon-x11-0 libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-randr0 libxcb-render-util0 libxcb-xinerama0 libxcb-xkb1 libxcb-shape0 libxcb-cursor0 libdbus-1-3 libglib2.0-0 libxi6 libsm6 libice6 libharfbuzz0b libfribidi0 > /dev/null

n64() {
  cargo xtask build n64 && docker run --rm -v "$PWD/target/n64:/w" trino-n64 sh -c 'mips64-elf-size -A /w/trino.elf | grep -E "text|data|bss|Total"' > "$LANE_OUT/size-$1.txt"
  cat "$LANE_OUT/size-$1.txt"
  cargo xtask test n64 --expansion-pak off 2>&1 | tee "$LANE_OUT/n64-$1.log"; r=${PIPESTATUS[0]}
  echo "n64 $1 $r"; rc=$((rc + r))
  grep -E "TRINO_MEM|slack=" "$LANE_OUT/n64-$1.log" | head -3
}
n64 paint
# 3DS, built in devkitPro's image and booted in Azahar.
docker run --rm -v "$PWD:/w" -w /w devkitpro/devkitarm:latest bash -c 'curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain nightly --component rust-src && export PATH=$HOME/.cargo/bin:$PATH && cargo xtask build 3ds --selftest'; r=$?; echo "3ds build $r"; rc=$((rc + r))
sudo chown -R "$(id -u):$(id -g)" . && rm -rf target/debug
cargo xtask emulators setup azahar && xvfb-run -a -s "-screen 0 1280x720x24" cargo xtask test 3ds --no-build --new3ds both; r=$?; echo "azahar $r"; rc=$((rc + r))
cp -r tests/golden/3ds/actual "$LANE_OUT/3ds-actual" 2>/dev/null
rm -rf target


git fetch -q --unshallow origin "$GITHUB_REF" && git checkout -q -f f0a8ba81 || exit 1
n64 wave4
echo "total failures $rc"
[ $rc = 0 ]
