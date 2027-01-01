# Lane trims: fmt, the skill mirrors, the content checks and the ROM's build
# (the shipped assets have a group with a data map alone).
fail=0
run() { echo "=== $*"; "$@" || { echo "=== FAILED: $*"; fail=1; }; }
run cargo fmt --all --check
run cargo xtask agents check
for p in pc n64 3ds web; do run cargo xtask trim check --platform $p; done
run cargo xtask scene check
run cargo xtask assets check
run cargo xtask build n64
exit $fail
