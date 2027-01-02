# Lane merge (#378): Firefox's web self-test again, with the sound output CI's
# web job gives it (run 53251041038 ran it without one).
sudo apt-get install -y pulseaudio > /dev/null 2>&1
pulseaudio --start --exit-idle-time=-1
pactl load-module module-null-sink sink_name=trino
(cd tools/web-test && npm ci > /dev/null && npx playwright install --with-deps firefox > /dev/null) \
  && cargo xtask build web --release \
  && TRINO_WEB_TIMEOUT=1500 TRINO_WEB_FIREFOX_HEADED=1 xvfb-run -a cargo xtask test web --no-build --browsers firefox > "$LANE_OUT/web.txt" 2>&1
c=$?
grep -E "web-test\] [a-z0-9-]+|^error|FAIL" "$LANE_OUT/web.txt" | cut -c1-600 | head -20
echo "firefox $c"; exit $c
