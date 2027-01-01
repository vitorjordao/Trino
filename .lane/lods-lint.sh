# Lane lods: format, lint, the crates without a window, the 3DS type check.
cargo fmt --all --check; a=$?
cargo clippy --workspace --all-targets -- -D warnings; b=$?
cargo test --no-fail-fast -p trino-scene; c=$?
cargo test --no-fail-fast -p trino-asset-pipeline --features watch; d=$?
cargo test --no-fail-fast -p xtask --test model_inspect --test scene_cli --test assets_cli --test feature_matrix --test scene_codegen; e=$?
echo "fmt $a clippy $b scene $c pipeline $d xtask $e"
exit $((a + b + c + d + e))
