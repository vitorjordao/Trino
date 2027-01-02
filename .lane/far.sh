# Temporary: far land variants' splits (not committed).
cargo test -q -p old-street --test zz_far -- --nocapture 2>&1 | grep -E "^error|FAR |panicked|test result" -A3
