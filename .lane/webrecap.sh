# The Web's frames while old_street loads (#380): a measurement patched into the
# self-test for this run only, which then stops.
python3 - <<'PY'
p = "apps/web/src/selftest.rs"
t = open(p).read()
def sub(old, new):
    global t
    assert t.count(old) == 1, old
    t = t.replace(old, new)
sub("enum Stage {\n    Engine,", "enum Stage {\n    Recap(Vec<u64>, usize, u64),\n    Engine,")
sub("        stage: Stage::Engine,\n", "        stage: Stage::Recap(Vec::new(), 0, 0),\n")
sub("            Stage::Engine => {\n                let r =", '''            Stage::Recap(times, ready, pumped) => {
                let g = trino_core::GroupId::from_name("old_street");
                times.push(host.platform.now_micros());
                if times.len() == 61 {
                    host.platform.load_group(g);
                }
                if times.len() > 61
                    && *ready == 0
                    && host.platform.group_state(g) == trino_core::LoadState::Ready
                {
                    *ready = times.len();
                }
                let from = host.platform.now_micros();
                host.pump_groups();
                *pumped = (*pumped).max(host.platform.now_micros() - from);
                if *ready > 0 && times.len() == *ready + 30 {
                    let d: Vec<u64> = times.windows(2).map(|w| w[1] - w[0]).collect();
                    let max = |s: &[u64]| s.iter().max().copied().unwrap_or(0) as f32 / 1000.0;
                    let loading = &d[60..*ready - 1];
                    let line = format!(
                        "TRINO_STEP:recap web old_street ready after {} frames; longest frame \\
                         idle {:.1} ms, loading {:.1} ms ({} over 20 ms), after {:.1} ms; longest pump {:.1} ms",
                        *ready - 61,
                        max(&d[..60]),
                        max(loading),
                        loading.iter().filter(|&&v| v > 20_000).count(),
                        max(&d[*ready - 1..]),
                        *pumped as f32 / 1000.0,
                    );
                    js::log(&line);
                    self.fail("recap measured".into());
                    return Flow::Continue;
                } else if times.len() % 600 == 0 {
                    js::log(&format!(
                        "TRINO_STEP:recap web frame {} state {:?} heap {}",
                        times.len(),
                        host.platform.group_state(g),
                        host.platform.memory().heap_used,
                    ));
                }
                if times.len() > 12000 {
                    self.fail(format!(
                        "recap: old_street never loaded: {:?}",
                        host.platform.group_state(g)
                    ));
                }
            }
            Stage::Engine => {
                let r =''')
open(p, "w").write(t)
PY
(cd tools/web-test && npm ci > /dev/null 2>&1 && npx playwright install --with-deps chromium > /dev/null 2>&1)
export TRINO_SKIP_BROWSER_INSTALL=1
for i in 1; do
  xvfb-run -a cargo xtask test web --browsers chromium > "$LANE_OUT/web-$i.log" 2>&1
  echo "== run $i"; grep -rh "recap web\|TRINO_TEST" target/web-test/*/console.log
  for f in target/web-test/*/console.log; do echo "$f: $(grep -h 'recap web' $f | head -1)"; done
done
grep -E "^error" -A10 "$LANE_OUT/web-1.log" | head -40
