# The old street's walk replayed in Azahar, New and old 3DS, GPU timings on:
# one TRINO_FT line a frame (measurement patch in the snapshot).
set -e
rustup toolchain install nightly-2026-11-18 --profile minimal -c rust-src
docker run --rm devkitpro/devkitarm:latest tar -C /opt -ch devkitpro | sudo tar -C /opt -x
export DEVKITPRO=/opt/devkitpro DEVKITARM=/opt/devkitpro/devkitARM TRINO_NIGHTLY=nightly-2026-11-18
sudo apt-get install -y -qq --no-install-recommends xauth libopengl0 libegl1 libgl1 libgl1-mesa-dri libfontconfig1 \
  libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-randr0 libxcb-render-util0 libxcb-xinerama0 libxcb-xkb1 \
  libxcb-shape0 libxcb-cursor0 libdbus-1-3 libglib2.0-0 libxi6 libsm6 libice6 libharfbuzz0b libfribidi0
cargo xtask emulators setup azahar
ini="$HOME/.config/azahar-emu/qt-config.ini"
mkdir -p "$(dirname "$ini")"
printf '[Debugging]\ninstant_debug_log=true\ninstant_debug_log\\default=false\n\n[Miscellaneous]\ncheck_for_update_on_start=false\ncheck_for_update_on_start\\default=false\nlog_filter=*:Info Debug.Emulated:Trace\nlog_filter\\default=false\n\n[Renderer]\nsimulate_3ds_gpu_timings=true\nsimulate_3ds_gpu_timings\\default=false\n\n[System]\nis_new_3ds=true\nis_new_3ds\\default=false\n\n[UI]\nconfirmClose=false\nconfirmClose\\default=false\n' > "$ini"
r=0
for new in false; do
  sed -i -e "s/^is_new_3ds=.*/is_new_3ds=$new/" -e "s/^is_new_3ds.default=.*/is_new_3ds\\\\default=false/" "$ini"
  grep -nE "simulate_3ds_gpu|is_new_3ds" "$ini"
  xvfb-run -a -s "-screen 0 1280x720x24" \
    cargo xtask replay run examples/old-street/walk.trec --platform 3ds > "$LANE_OUT/replay-new-$new.txt" 2>&1 || r=$?
  cp "$HOME/.local/share/azahar-emu/log/azahar_log.txt" "$LANE_OUT/azahar-new-$new.log" || true
  grep -hE "Simulate3DSGPUTimings|IsNew3ds|TRINO_HW|TRINO_REPLAY:|TRINO_HEAP" "$LANE_OUT/azahar-new-$new.log" | cut -c1-200 | head -12
  grep -c "TRINO_FT:" "$LANE_OUT/replay-new-$new.txt" || true
done
exit $r
