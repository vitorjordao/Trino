#!/bin/sh
# Records the pictures and clips of docs/unity/README.md from the real editor
# (headless, needs a GPU) and encodes them with ffmpeg. From the repository:
#
#   sh docs/unity/media/make.sh
#
# The editor draws every frame: `unity_guide_media` in
# crates/editor/src/ui_tests_shell.rs drives it through its own input.
set -eu
root=$(cd "$(dirname "$0")/../../.." && pwd)
out="$root/target/evidence/unity"
media="$root/docs/unity/media"
cd "$root"
rm -rf "$out"
TRINO_UNITY_MEDIA="$out" cargo test -p trino-editor unity_guide_media -- --ignored --test-threads=1
cp "$out"/*.png "$media"/
for clip in navigation tools scenes; do
    frames="$out/$clip/f%04d.png"
    ffmpeg -y -loglevel error -framerate 20 -i "$frames" \
        -c:v libx264 -pix_fmt yuv420p -crf 24 -movflags +faststart "$media/$clip.mp4"
    ffmpeg -y -loglevel error -framerate 20 -i "$frames" \
        -vf "fps=10,scale=720:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=128[p];[b][p]paletteuse=dither=bayer:bayer_scale=4" \
        "$media/$clip.gif"
done
ls -la "$media"
