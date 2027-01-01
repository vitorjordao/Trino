cargo test --no-fail-fast -p trino-platform-pc --test surface_maps --test lod_fade --test surface_layers; a=$?
cargo test --no-fail-fast -p trino-asset-pipeline; b=$?
echo "pc $a pipeline $b"; exit $((a + b))
