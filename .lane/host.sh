# The walk's tests and lints (issue #361): the N64's draw scale.
set -u
cargo fmt --all --check; f=$?
cargo test -p old-street --test scale --test walk --test codegen; t=$?
cargo clippy -p old-street --all-targets -- -D warnings; c=$?
echo "fmt=$f test=$t clippy=$c"
[ $f$t$c = 000 ]
