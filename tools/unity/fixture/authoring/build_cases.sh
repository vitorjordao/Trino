#!/usr/bin/env bash
# Builds the cases export version 2 added to the fixture (spec section 12.1) with Unity in batch
# mode: copies FixtureCases.cs into the project's Assets/Editor, runs it, removes the copy.
#
#   tools/unity/fixture/authoring/build_cases.sh [path/to/Unity]
#
# Close the fixture in the Editor first (a project opens once). The media it needs are made
# beforehand by `python3 generate_media.py v2` and `blender -b --python generate_fbx.py -- cluster`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
project="$(dirname "$here")"
unity="${1:-${UNITY:-$HOME/Unity/Hub/Editor/6000.3.24f1/Editor/Unity}}"
log="${TMPDIR:-/tmp}/trino-fixture-cases.log"

if pgrep -f 'Editor/Unity -batchmode' >/dev/null; then
    echo "another Unity batch run is going: one at a time" >&2
    exit 1
fi

mkdir -p "$project/Assets/Editor"
cp "$here/FixtureCases.cs" "$project/Assets/Editor/FixtureCases.cs"
trap 'rm -f "$project/Assets/Editor/FixtureCases.cs" "$project/Assets/Editor/FixtureCases.cs.meta"' EXIT

"$unity" -batchmode -nographics -projectPath "$project" \
    -executeMethod Trino.Fixture.Editor.FixtureCases.BuildAll -quit -logFile "$log" || {
    echo "Unity failed; the log is $log" >&2
    grep -n 'error CS\|\[FixtureCases\]' "$log" | head -20 >&2 || true
    exit 1
}
grep -n '\[FixtureCases\]' "$log" | head
