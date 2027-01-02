# Lane relief (#368): the bake-side feature must not enter the console image:
# the base console's image against the merged env/wave5's (404f710d), by symbol.
rc=0
run() { echo "=== $*"; "$@"; r=$?; echo "=== rc=$r ($*)"; [ $r -eq 0 ] || rc=1; }
run rustup toolchain install nightly-2026-11-18 --profile minimal --component rust-src
run cargo xtask emulators setup ares
run git fetch --depth 1 origin 404f710dab1562b7a2f5dec2af1a52ce3bbe5a82
run git worktree add ../base FETCH_HEAD
sizes() { docker run --rm -v "$1:/w" trino-n64 sh -c 'mips64-elf-size /w/trino.elf; mips64-elf-nm -S --size-sort -C /w/trino.elf'; }
run cargo xtask build n64
sizes "$PWD/target/n64" > "$LANE_OUT/size.txt"
(cd ../base && run cargo xtask build n64)
sizes "$PWD/../base/target/n64" > "$LANE_OUT/size-base.txt"
python3 - "$LANE_OUT/size-base.txt" "$LANE_OUT/size.txt" > "$LANE_OUT/size-diff.txt" <<'PY'
import collections, re, sys
def read(path):
    head, out = [], collections.Counter()
    for line in open(path):
        m = re.match(r'[0-9a-f]+ ([0-9a-f]+) (\w) (.*)', line)
        if m:
            out[m[2].lower() + ' ' + re.sub(r'::h[0-9a-f]{16}$', '', m[3].strip())] += int(m[1], 16)
        else:
            head.append(line.rstrip())
    return head, out
(h0, a), (h1, b) = read(sys.argv[1]), read(sys.argv[2])
print('base', h0[1] if len(h0) > 1 else h0)
print('lane', h1[1] if len(h1) > 1 else h1)
rows = sorted(((b[k] - a[k], k) for k in set(a) | set(b) if b[k] != a[k]), key=lambda r: -abs(r[0]))
for d, k in rows[:80]:
    print(f'{d:+8d} {k[:200]}')
PY
head -82 "$LANE_OUT/size-diff.txt"
run cargo xtask test n64 --expansion-pak off
exit $rc
