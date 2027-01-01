# The tests of the review's findings, before the fixes: they are expected to fail.
set -u
cargo test --no-fail-fast -p trino-scene --test follow_random --test prefab_told --test platform_variants
cargo test -p trino-asset-pipeline --test products a_bake_knows
