#!/bin/sh
# Makes every picture and film of the apps again, in the order in which one needs the other. README.md says what it needs.
#
#   sh tools/shots/all.sh <checkout> <out> [<setup windows, English> <setup windows, German>]
set -eu
[ $# -eq 2 ] || [ $# -eq 4 ] || { sed -n '4p' "$0"; exit 2; }
checkout=$1 out=$2
cd "$(dirname "$0")/../.."
mkdir -p "$out/android" "$out/desktop" "$out/console" "$out/setup"
cp tools/shots/android.txt "$out/android/scenes.txt"
cp tools/shots/desktop.txt "$out/desktop/scenes.txt"

# What the apps' tests lay under their own screens: a still of this site's game, and the PC's code as a phone's camera sees it.
node tools/shots/art.mjs "$out/android"
REPO="$checkout" node tools/shots/console.mjs "$out/console"
ONLY=seen-by-phone node scene/apps.mjs "$out/android" "$out/console"

(cd "$checkout" && NIGHTJAR_PREVIEW_OUTPUT="$out/android" python3 tools/build_lock.py --lane gradle -- \
  ./client/gradlew -p client --no-daemon --max-workers=3 :app:testDebugUnitTest --rerun --tests '*.demo.DesignShotsTest' --tests '*.ui.OverlayShotsTest')
(cd "$checkout" && NIGHTJAR_SHOTS="$out/desktop" python3 tools/dev.py cargo --client -- test --locked -p nightjar-desktop-ui --lib scene_screenshots -- --ignored)

# Windows draws setup's windows, so they come from there. Without them the last ones stay.
[ $# -eq 2 ] || node scene/setup.mjs "$3" "$4" "$out/setup"

node tools/shots/convert.mjs "$out/android" "$out/desktop" "$out/console"
node scene/apps.mjs "$out/android" "$out/desktop" "$out/console" "$out/setup"
