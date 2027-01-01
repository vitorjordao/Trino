# the libs the review's fixes touch, debug_view, impostors, view_cli
set -x
cargo test --no-fail-fast -p trino-core -p trino-render-wgpu -p trino-asset-pipeline -p trino-scene -p trino-runner-pc; a=$?
cargo test --no-fail-fast -p trino-platform-pc --features gamepad --test debug_view; b=$?
cargo test --no-fail-fast -p xtask --test view_cli --test kit --test impostor_cli --test texel_cli --test art_tools; c=$?
echo "libs $a debug_view $b xtask $c"; exit $((a + b + c))
